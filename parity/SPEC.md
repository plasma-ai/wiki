# Parity Harness Specification

The harness runs two engines on the same tree, with the same clock, environment
and arguments, and reports everything they do differently: a byte of either
stream, an exit code, a byte or a mode of any file, a file that one of them
touched, and a cache entry. It excuses only what the registry of differences
lists (Registry, below). A run with no other difference is the proof that the
two engines are interchangeable on that tree.

The harness is a development tool. It lives in `parity/` and is not part of the
wheel or the sdist.

## Running It

```bash
# build the oracle checkout and the venvs of the v1 sides
python -m parity oracle ensure

# hold the oracle file level with v1
python -m parity oracle check

# compare two sides over the matrix, or v1 with a second engine
python -m parity matrix {--a NAME --b NAME [--registered] | --engine NAME [--doctored]} \
    [--sides SIDES] --corpora CORPORA --work DIR --out DIR

# check the harness itself with one side
python -m parity selfcheck --side NAME [--sides SIDES] \
    --corpora CORPORA --work DIR --out DIR

# check the classifiers of the registry with one side
python -m parity registry --side NAME [--sides SIDES] \
    --corpora CORPORA --work DIR --out DIR [--release]

# run v1's CLI tests and the terminal table through the dispatcher
python -m parity suite [--engine NAME] [--sides SIDES] --work DIR --out DIR

# record the calls of v1's tests and replay them as command lines
python -m parity replay [--engine NAME] [--sides SIDES] [--every-mode] --work DIR --out DIR

# run the command lines of the argv table on v1 and on a second engine
python -m parity argv [--engine NAME] [--sides SIDES] --work DIR --out DIR

# write the fixture families and run the matrix on each
python -m parity fixtures [--engine NAME [--doctored]] [--sides SIDES] [--every] \
    --work DIR --out DIR

# perturb each corpus by a seed and run the matrix on what the seed leaves
python -m parity perturb corpus [--engine NAME] [--sides SIDES] \
    --corpora CORPORA [--seed N] --work DIR --out DIR

# perturb small trees by many seeds and run a short stage on each
python -m parity perturb loop [--engine NAME] [--sides SIDES] [--corpora CORPORA] \
    [--seed N | --fresh N] [--jobs N] --work DIR --out DIR

# compare the alt side with the oracle and read the names of each wiki
python -m parity interpreters --corpora CORPORA --work DIR --out DIR

# replay the merges of each corpus's history and compare the sides on each
python -m parity merges [--engine NAME] [--sides SIDES] --corpora CORPORA \
    [--cache DIR] [--new] [--sample N] [--whole] [--whole-sample N] \
    [--one-thread N] [--commit COMMIT] [--jobs N] [--at DIR] --work DIR --out DIR

# run a gate: the layers of the harness on the corpora, each timed
python -m parity gate {full,daily} [--engine NAME] [--sides SIDES] --corpora CORPORA \
    [--loop LABEL] --cache DIR [--jobs N] --work DIR --out DIR

# run the daily gate job, or a stored day again on the build of another commit
python -m parity daily {--corpora CORPORA | --rerun RESULT --commit COMMIT} \
    [--engine NAME] --repo DIR --cache DIR [--jobs N] --work ROOT --out RESULT

# run a command in the Linux container
python -m parity container [--commit COMMIT] [--out DIR] COMMAND [ARG ...]

# hold a built wheel and sdist to what the package keeps for whoever installs it
python -m parity contracts --wheel FILE --sdist FILE [--check NAME] --work DIR --out DIR

# hold update and the repository's Markdown formatter to a fixed point on each wiki
python -m parity mdformat [--engine NAME] [--sides SIDES] --corpora CORPORA \
    [--corpus LABEL] --work DIR --out DIR

# write a converged wiki of a given size, for timing an engine
python -m parity scale --files N [--seed N] --work DIR

# count the system calls of the Rust side against their record
python -m parity syscalls [--write] --work DIR

# hold the format map to v1 at the oracle commit
python -m parity formatmap

# hold the narration table to v1 at the oracle commit
python -m parity narration

# hold the character tables of the Rust engine to the oracle's interpreter
python -m parity tables [--write]

# put the functions a probe answers for to the same cases on two sides
python -m parity probe [--engine NAME] [--sides SIDES] [--corpora CORPORA] \
    [--name NAME] [--cases N] [--seed N | --fresh] [--every] --work DIR --out DIR
```

A side name is `oracle`, `alt` or `crossed`, the three v1 sides that
`parity/oracle.toml` names (Oracle, below), `rust`, the binary cargo builds from
this checkout (Sides, Rust side), or a side that the `SIDES` file declares.
`SIDES` may not declare a side under the name of a v1 side or of the Rust side.

Every command reads `parity/oracle.toml` and asks git where the repository and
its main checkout are, whichever sides a run names. So the harness needs git on
`PATH`, and its folder must lie in a checkout of the repository.

`--corpus LABEL` (repeatable) picks corpora; the default is every corpus of the
file. `--now` sets the fixed instant. `matrix` and `selfcheck` take `--seed`,
the seed of the matrix sample. `matrix` also takes `--stage NAME` (repeatable)
and `--keep`, which leaves the snapshot and every tree in the work folder.

The three commands exit 0 when every result is the expected one and 1 otherwise.
For `matrix` that is no difference, and no command the registry excuses unless
`--registered` or `--engine` is given (Registry, Second engine). `--a` and `--b`
name two whole sides, each of which runs every case. `--engine` names a second
engine in their place: it is compared against v1 on the cases of the ported
commands, and once more on one thread (Partial Engine, below), and the run holds
the clean check of the self-check too, v1 against itself under a second hash
seed (Self-Check, Where it runs). `--doctored` also runs the doctored checks, on
v1's runs of the stages they change. A run whose clean check or doctored check
fails exits 2 once every corpus has run: v1 that differs from itself, or a
harness that misses a doctored difference, proves nothing about an engine on
that corpus. A run that would compare nothing exits 2 with a message, before it
snapshots anything: a corpora file with no corpus, an unknown corpus label,
stage name or side name, the same side named as `--a` and `--b`, `--engine`
beside `--a`, `--b` or `--registered`, neither form, `--doctored` with no
`--engine` or with `--stage` or `--keep`, an `--engine` that is the v1 side
itself or that no ported command of the matrix would reach, a sides or corpora
file whose values have the wrong shape, a `--now` that is not an instant in the
form `WIKI_FREEZE_TIME` takes, a checkout or a work folder the harness refuses
(see Snapshots), a side or a `describe` command that cannot be started, a side
whose `--version` fails or prints nothing, a side that does not prove its
identity, a v1 side the oracle rules refuse, a Rust side that is not built or is
stale (Sides, Rust side), or a registry file that breaks a rule of Registry. An
error of the harness itself prints a Python traceback and exits 2 as well, so
exit 1 always means that a result is not the expected one.

The harness makes `<work>/<label>` for each corpus; it must not exist
beforehand. `matrix` removes it at the end unless `--keep` is given, or the
clean check or a doctored check failed, which leaves the snapshot for
`selfcheck --side oracle` to run again on the same tree; the clean check's runs
leave no slot there. `selfcheck` and `registry` remove it when every check
passed; otherwise they leave the snapshot and, under
`failed/<check>/<stage>/<run>/`, the slot of every run of each failed check. A
doctored check runs its doctored side alone, so it leaves that side's slots; the
undoctored side's are the clean check's. An error of the harness itself leaves
the folder as it stood.

`SIDES` is a TOML file with one table per side:

```toml
[candidate]
argv = ["/path/to/venv/bin/wiki"]

[reference]
argv = ["/path/to/python", "-P", "/path/to/wrapper.py"]
notice = false
env = { EXAMPLE = "1" }
describe = ["/path/to/python", "-P", "/path/to/describe.py"]
judge = ["/path/to/python", "-P", "/path/to/judge.py"]
caches = { counts = "word_counts.own.json", search = "search.own.db" }
```

`describe` is optional. It is a whole command, run once under the side's
environment before anything is snapshotted, and its stdout goes into the result
file. Both sides of a release may report the same version, so this is where a
result file says what each side is made of: the interpreter, the versions of the
dependencies, and the commit or the path of the package. A `describe` that fails
ends the run with exit 2.

`judge` is optional too. It is a whole command that answers what the side's
interpreter makes of an input, as `parity/judge.py` does (Registry,
Classifiers). `caches` is optional as well: the names of the side's two cache
files, v1's unless stated (Sides, Caches).

`CORPORA` is a TOML file with one table per corpus. The harness reads corpus
paths from this file only. Labels are neutral (`corpus-a`), and the file that
maps them to real checkouts stays outside the repository.

```toml
[corpus-a]
checkout = "/path/to/checkout"
root = "wiki"
```

`checkout` is the folder to snapshot, and `root` is the wiki root below it.

Each corpus gets one result file, `<out>/<label>.json`. It records the host
(platform, Python, SQLite, git, the system git config), the instant, each side's
argv, variables, identity, reported version and description, for the Rust side
the paths that differ from its commit (`dirty`), the status of every registry
entry, the sample, the folders the snapshot left out (Snapshots), for every
stage how many commands of each run ended with each exit code, which searches
found nothing and which commands a registry entry excused, and for every case
the side that ran it, the exit code, the size and sha256 of both streams, and
the touched count on every run. A run with a second engine also records the
ported commands, and for every stage how many cases the engine took and which it
left to v1 (Partial Engine). A run that holds the clean check records, for every
stage, its runs, exit codes, differences and excused commands under `clean`, and
the verdict with what it found under `clean` at the top; `--doctored` adds the
doctored checks under `checks`, in the form `selfcheck` writes them. `matrix`
saves the streams of a case under `<out>/<label>/<stage>/` when they differ, an
excused case included, and `selfcheck` and `registry` save those of a failed
check under `<out>/<label>/<check>/<stage>/`. `selfcheck` and `registry` both
write `<out>/<label>.json`, so each takes an `--out` folder of its own. Result
files hold corpus paths and text, so they stay outside the repository too.

`suite` takes no corpus: its tests make their own wikis (CLI Suite, below). It
exits 0 when every test passes and the terminal table shows no difference, and 1
otherwise. It exits 2 with a message, before it runs a test: on an `--engine`
that is the v1 side itself or that no file declares, on an `--engine` when
`parity/ported.toml` lists no command, on a list that breaks a rule of Ported
Commands, on a side that cannot be started or does not prove its identity, and
on a work folder it refuses. `--test ID` (repeatable) runs the named test files
or tests in place of all of them, and `--jobs N` sets how many processes run the
tests. It makes `<work>/suite`, which must not exist beforehand, and removes it
when the run passed. It writes `<out>/suite.json`, what pytest printed as
`<out>/suite/pytest.txt`, and both outputs of each terminal case whose output
differs under `<out>/suite/`. The first two are written once the tests have run,
before the terminal table starts, and the result file takes the table when it
ends: an error of the table leaves the tests' result behind.

`replay` takes no corpus either: it runs on the trees v1's tests make (Replay,
below). It exits 0 when the sides differ in nothing and it has no finding, and 1
otherwise. It exits 2 with a message, before it runs a test, on what `suite`
refuses, on a routing table that breaks a rule of Routing and on a kind list
that breaks a rule of Kinds. `--test` and `--jobs` are those of `suite`.
`--every-mode` also replays each call of an engine method in every other output
mode of its command (Replay, Modes). It makes `<work>/replay`, which must not
exist beforehand, and removes it when the run passed. It writes
`<out>/replay.json`, what pytest printed as `<out>/replay/pytest.txt`, the
recorded format calls as `<out>/replay/formats.jsonl`, and both streams of every
run of each call that differs or is unfaithful under `<out>/replay/`, the mode
in the name of a call replayed in another mode than its own.

`argv` takes no corpus: it makes one small wiki (Argv Table, below). It exits 0
when no case differs and, with no `--engine`, its control is reported, and 1
otherwise. It exits 2 with a message, before it runs a case: on an `--engine`
that is the v1 side itself or that no file declares, on a table that breaks a
rule of Argv Table, on a side that cannot be started or does not prove its
identity, and on a work folder it refuses as `suite` does. It makes
`<work>/argv`, which must not exist beforehand, and removes it when the run
passed. It writes `<out>/argv.json`: the sides, each case with every side's exit
code and the size and sha256 of both streams, the differences, the excused
commands and the control; and both streams of every side on each case that
differs or is excused, under `<out>/argv/`, by the case's number in the table.

`fixtures` takes no corpus: it writes its own (Fixture Families, below) and runs
each as `matrix` runs a corpus, the clean check with an engine among it, and
with `--doctored` the doctored checks on each family that runs the matrix's
stages. It exits 0 when no family shows a difference, and 1 otherwise; a family
whose clean check or doctored check fails makes it exit 2, as `matrix` does. It
exits 2 with a message, before it writes a family: on `--doctored` with no
`--engine`, on an `--engine` that is the v1 side itself or that no file
declares, on a family the generator does not have, on a family named twice, on a
tree a second engine refuses (Refused Trees, below), on a named family that the
file system of the work folder cannot hold, on a side that cannot be started or
does not prove its identity, and on a work folder that exists, lies inside a
repository or lies below a folder that holds `.wiki/settings.json`.
`--family NAME` (repeatable) picks families; the default is every family the
file system can hold, and the run names the ones it leaves out. `--every` leaves
none out: the run exits 2 where the file system cannot hold a family, and CI
runs the families this way. `--now` and `--seed` are those of `matrix`. It makes
`<work>/fixtures`, which must not exist beforehand, and removes it when the run
passed; a failed run leaves the checkouts it wrote under
`<work>/fixtures/trees/`. Each family gets a result file, `<out>/<family>.json`,
in the form `matrix` writes for a corpus, and the streams of a case that differs
are saved under `<out>/<family>/<stage>/`.

`perturb` changes trees by a seed and runs each as `matrix` runs a corpus
(Perturbation, below). `perturb corpus` takes each corpus of the file once, and
`--seed N` names the seed in place of a fresh one. `perturb loop` takes small
trees once for every seed: the example wiki and the fixture families, or with
`--corpora` the wiki of each corpus. `--family NAME` (repeatable) and `--every`
pick among the small trees as they pick families for `fixtures`. Its seeds are
the committed list, the ones `--seed N` (repeatable) names, or `--fresh N` new
ones, and `--jobs N` sets how many trees run at once. `--engine`, `--sides`,
`--corpus` and `--now` are those of the other commands. Both exit 0 when no tree
shows a difference or a finding, and 1 otherwise. They exit 2 with a message,
before a tree is written: on what `fixtures` refuses of an engine, a tree and a
work folder; on a corpus the harness cannot snapshot, a corpus named twice, and
in a loop a corpus whose wiki root is no folder; on a seed list or a kind list
that breaks a rule; on a kind list that disagrees with the operators
(Perturbation, Kinds); on `--fresh` with `--seed`, or with a count below one; on
`--jobs` below one; and on `--family` or `--every` with `--corpora`. With an
engine each tree holds the clean check too, and one whose clean check fails
makes the run exit 2 once every tree has run, as `matrix` does; a loop prints
the clean check of such a tree alone. They make `<work>/perturb`, which must not
exist beforehand, and remove it when the run passed. A corpus gets a result file
`<out>/<label>.json` in the form `matrix` writes, with the seed, what the
perturbation did, the kinds each of its trees showed and the findings; the
streams of a case that differs are saved under `<out>/<label>/<stage>/`. A tree
of a loop gets `<out>/<label>.json` with one row for each seed (differences,
findings, excused commands, seconds), written again as each seed ends, and for
each seed that failed the whole result as `<out>/<label>/<seed>.json`, with the
streams under `<out>/<label>/<seed>/<stage>/`. A tree that ends in an error
under a seed (a copy or a tap that fails, a write that is refused) costs the run
no other result: its line and its row hold the error, the traceback goes to
stderr, the other trees and seeds run on, and the run exits 2 with its work
folder left in place. `<out>/perturb.json` records the run: the mode, the seeds,
the trees, how many failed, how many ended in an error, and the findings of the
whole run. A corpus that failed keeps its perturbed snapshot under
`<work>/perturb/runs/<label>/<seed>/`, because its checkout may move on; a tree
of a loop is written again from its seed.

`interpreters` compares the alt side with the oracle on each corpus of the file
(Interpreters Run, below). `--corpus`, `--now` and `--seed` are those of
`matrix`. It exits 0 when no corpus shows a difference, a command the registry
excuses, or a name that holds a changed code point, and 1 otherwise. It exits 2
with a message, before it snapshots anything: on what `matrix` refuses of a
corpora file, a corpus, a work folder and a side, on a corpus named twice, and
on an oracle file whose crossed side does not cross the other two. It makes
`<work>/<label>` for each corpus, which must not exist beforehand, and removes
it when the corpus passed; a corpus that failed keeps its snapshot there,
because its checkout may move on. A corpus gets a result file
`<out>/<label>.json` in the form `matrix` writes, with the three sides, how many
code points the two interpreters do not agree on, the second run with the cause
of each difference and what the crossed side shows alone, and the names the scan
read and found. The streams of a case that differs are saved under
`<out>/<label>/<stage>/`, and those of the second run under
`<out>/<label>/crossed/<stage>/`.

`merges` replays the merge commits of each corpus's history (Merge History,
below). `--engine`, `--sides`, `--corpus` and `--now` are those of the other
commands, and `--jobs N` sets how many merges run at once. `--commit COMMIT`
(repeatable) names the merges to replay, each by its commit or the start of it,
in place of all of them. It exits 0 when no merge shows a difference, and 1
otherwise; with no `--engine` a command the registry excuses is a result that is
not the expected one. It exits 2 with a message, before it snapshots a
repository: on what `matrix` refuses of a corpora file, a side and a work
folder; on a corpus named twice; on a corpus whose checkout is no repository; on
`--sample` or `--jobs` below one; on `--new` with no `--cache`; and on a
`--commit` that names no merge commit of the run's histories, which it reads
from the checkouts. It makes `<work>/merges`, which must not exist beforehand,
and removes it when the run passed. `--at DIR` names the folder the merges run
in (Merge History, Path) in place of `<work>/merges/at`: a folder the harness
refuses as it refuses a work folder, and removes when the run ends. A history
gets a result file `<out>/<history>.json`: the host and the sides as `matrix`
records them, what the cache is keyed on, the commit the snapshot stood at, how
many merges its history holds, what the replayed merges were, and one row for
each merge, in the form `matrix` writes for a stage, with the seconds each
side's pass took and the processor seconds of the side's own processes. The
streams of a case that differs are saved under
`<out>/<history>/<commit>/<stage>/`. A merge that ends in an error (a checkout
git refuses) costs the run no other result: its row holds the error, the
traceback goes to stderr, the other merges run on, and the run exits 2 with its
work folder left in place.

`gate` runs a full or a daily gate (Gates, below) and exits with the highest
exit code of its steps, as that section says.

`container` runs one command in the Linux container (Container, below) and exits
with that command's exit code. It exits 2 with a message when it is given no
command, when `--commit` names no commit, and when Docker is not installed or
its daemon does not answer.

`contracts` takes no corpus and no side: it checks the wheel and the sdist that
a build of this checkout made (Contracts, below). It exits 0 when every check
holds, and 1 otherwise. It exits 2 with a message, before it installs anything:
on a wheel or an sdist that is no file, on a check named twice, on a work folder
that exists or lies inside a repository, on a `PATH` that holds no uv or no git,
on a system folder that holds a `cargo`, and on a list of ported commands that
cannot be read. `--check NAME` (repeatable) picks checks; the default is every
check. It makes `<work>/contracts`, which must not exist beforehand, and removes
it when the run passed. It writes `<out>/contracts.json`: the host with its git
and its uv, the paths that differ from the commit among those a build reads
(`dirty`), the two files, the version, the commit, the interpreter, v1's commit
and version, and each check with its findings, what it waits on and its seconds.
What each command of an installer printed is saved under
`<out>/contracts/<check>/`. A check of the command line that waits is printed
with what it waits on, a line then names every check that waits, and a check
that waits is no finding.

`mdformat` holds `update` and the repository's Markdown formatter to a fixed
point on each corpus of the file (Formatter Fixed Point, below). `--engine`,
`--sides`, `--corpus` and `--now` are those of `perturb`. It exits 0 when no
corpus shows a difference or a finding and the control shows what it must, and 1
otherwise. It exits 2 with a message, before it snapshots anything: on what
`perturb corpus` refuses of an engine, a corpora file, a corpus and a work
folder, on an engine that leaves `update` or `update --full` to v1, and on a
`PATH` that holds no uv. It makes `<work>/mdformat`, which must not exist
beforehand, and removes it when the run passed; a corpus that failed keeps its
snapshot and its trees under `<work>/mdformat/runs/<label>/`, because its
checkout may move on. A corpus gets a result file `<out>/<label>.json`: the host
and the sides as `matrix` records them, the formatter's version, each stage in
the form `matrix` writes, the differences, and for each run of a formatted tree
what the formatter did and the findings. The streams of a case that differs are
saved under `<out>/<label>/<stage>/`. `<out>/mdformat.json` records the run: the
corpora, the control, how many corpora failed, and the seconds.

The sections below are the rules of the harness, one part each: the oracle,
sides, snapshots, comparison, caches, the matrix, the partial engine, the
fixture families, the perturbation, the merge history, the interpreters run, the
registry, the self-check, the CLI suite, the argv table, the replay, with the
account a whole replay gives of v1's tests and kinds, the gates, the container,
and the contracts.

## Oracle

The oracle is v1 at the commit that `parity/oracle.toml` names: the merge base
of this branch and the branch v1 lives on. Every comparison against v1 runs v1
from one checkout of that commit, and `python -m parity oracle ensure` is the
only way that checkout is made.

```toml
commit = "<the oracle commit>"
version = "<what wiki --version prints at that commit>"
base = "<the branch v1 lives on>"
pending = "<a branch that holds the commit until the base branch does>"

[sides.oracle]
python = "<the interpreter's version>"
unicode = "<the version of its Unicode tables>"
libyaml = "<the libyaml its PyYAML C loader is built on>"
constraints = "constraints/oracle.txt"

[[unmerged]]
commit = "<a v1 commit this branch has not merged>"
reason = "<why it waits>"
```

`pending` and `unmerged` are optional.

- **Checkout.** A detached worktree at the oracle commit, beside the main
  checkout: `worktrees/<repository>-oracle-<the commit's first seven digits>`.
  When the oracle moves, the old checkout is removed with `git worktree remove`
  once no branch names its commit. `ensure` makes a checkout again when its
  folder was deleted some other way.
- **Sides.** v1 has three sides, and all run the oracle commit. `oracle` defines
  parity. `alt` is the commit under a second interpreter that v1 supports, with
  its own package versions. `crossed` is the alt side's interpreter under the
  oracle side's packages, the side a difference between the other two runs on
  once more (Interpreters Run). Each side has a venv in the checkout,
  `.venv/<side>`: a uv-managed interpreter of the named version; exactly the
  packages its constraints file pins; and the checkout itself installed in
  place, so the side imports `wiki` from the checkout.
- **Interpreter build.** The named version is the same CPython release on every
  host, but not the same build: uv installs the build its own release lists and
  keeps one it has already installed. The build and the SQLite inside it can
  therefore differ between two hosts. Nothing names them, and the result file
  records both for each v1 side.
- **Pins.** A constraints file pins every package of its venv, one
  `name==version` per line. `oracle.toml` names what a package pin cannot: the
  interpreter, its Unicode tables, and the libyaml inside PyYAML's C loader.
  Every side pins the PyYAML built on libyaml 0.2.5, so the loader is no
  difference between the sides. The `oracle` side pins the `tzdata` package,
  which v1's tests of zone files import: with it v1 also loads a zone no folder
  of the search path holds a file of, the case D3 registers.
- **Refusals.** `ensure`, and every run that names a v1 side, refuse a checkout
  whose `HEAD` is not the oracle commit, and one with a changed, added or
  deleted file under `wiki/` or `tests/`. They refuse a venv whose interpreter,
  Unicode tables, libyaml, `wiki` version, `wiki` import path or set of
  installed packages differs from what the side names. `ensure` builds such a
  venv again from nothing, and refuses it if it still differs; a run never
  builds.
- **Inside a side's interpreter.** The checkout is installed in place, so a
  side's interpreter can import every top-level folder of the oracle commit, a
  `parity` folder among them. Harness code that runs there is a script run by
  its path with `-P` (the launcher; `facts.py`, which prints what the
  interpreter is made of; `judge.py`, which answers the classifiers; `tap.py`,
  which names the kinds a tree shows; and `points.py`, which prints what the
  interpreter makes of every code point), never an import of `parity`. The
  pytest plugins of the CLI suite and of the replay are loaded there by names of
  their own (`parity_suite`, `parity_record`), from a folder that holds the
  harness's plugins and nothing else.

`python -m parity oracle check` holds `oracle.toml` level with v1, by three
checks. It reads branches as the remote-tracking references hold them, so fetch
first. It exits 1 when a check fails, and `--skip NAME` (repeatable) leaves one
out. An error of the harness itself exits 2 from the `oracle` commands as well,
so exit 1 always means that a check failed.

| Check     | Holds when                                                                                        |
| --------- | ------------------------------------------------------------------------------------------------- |
| `base`    | `commit` is the merge base of `HEAD` and the branch that holds v1.                                |
| `level`   | Every commit of v1 is merged into `HEAD`, or `unmerged` lists it with a reason.                   |
| `removed` | No path that `parity/removed.txt` lists, one per line, is tracked: a removed v1 path is not back. |

- **Pending branch.** While `pending` names a branch that holds a commit the
  base branch lacks, that branch holds v1: `base` takes the merge base with it,
  and `level` counts the unmerged commits of both branches. Once the base branch
  holds it, or the branch is gone, the base branch alone holds v1.
- **Removed paths.** A line of `parity/removed.txt` names a file or a folder,
  and a folder covers every file below it. A file that v1 adds to a removed
  folder merges with no conflict at the next sync, and the folder's line is what
  fails the check then.
- **Where they run.** `base` and `removed` depend on the tree alone and run on
  every pull request. `level` changes when v1 gains a commit, so it runs where a
  person or an agent reads it: at the start of a work session and at each gate.

## Sides

A side has a name, an argv prefix, variables of its own, a `notice` flag, an
optional `describe` command, an optional `judge` command, an optional `tap`
command, an optional `points` command, an optional identity, and the names of
its two cache files. The harness appends the wiki arguments to the prefix. The
environment is built from nothing:

| Variable              | Value                                                                            |
| --------------------- | -------------------------------------------------------------------------------- |
| `PATH`                | the folder of the git the harness resolves, then `/usr/bin:/bin:/usr/sbin:/sbin` |
| `HOME`                | `<slot>/home`                                                                    |
| `WIKI_CONFIG_DIR`     | `<slot>/home/wiki_config`                                                        |
| `OFFLINE_MODE`        | `true`                                                                           |
| `GIT_CONFIG_GLOBAL`   | `<slot>/home/.gitconfig`, an empty file                                          |
| `GIT_CONFIG_NOSYSTEM` | `1`                                                                              |
| `LANG`                | `C.UTF-8`                                                                        |
| `TZ`                  | `<+0545>-05:45`                                                                  |
| `WIKI_FREEZE_TIME`    | the run's instant                                                                |

The side's own variables are applied last. stdin is the null device.

- **Zone.** `TZ` is a POSIX zone string, which needs no zone files, at an odd
  offset from UTC. An engine that renders a stamp in local time where the other
  uses the wiki's zone then shows a difference; under `TZ=UTC` it would not.
- **Git config.** The Python engine removes every `GIT_*` variable but
  `GIT_CEILING_DIRECTORIES` and `GIT_OPTIONAL_LOCKS` from the git commands it
  runs. Those commands find the same empty global config as `$HOME/.gitconfig`,
  and they still read the system config, which no variable left to them can
  switch off. The result file records `git config --system --list`.
- **Notice.** An engine prints one fixed line first on stderr when
  `WIKI_FREEZE_TIME` fixes its clock. On a side with `notice = true` (the
  default) the harness removes that line when it is the first line of stderr. A
  side that fixes its clock through a wrapper prints no notice and sets
  `notice = false`. A notice on a side that does not declare it is a stderr
  difference. Every matrix command reads the clock variable, so a side that
  declares the notice must print it on each one: a command without it is a
  `notice` difference, since that side's clock was not fixed. A command that the
  argument parser ends, with a usage error or a help page, reads no clock. Its
  case says so, and a side that declares the notice must then print none: one
  that does shows a `notice` difference, and the line stays in its stderr.
- **Hash seed.** Outside the self-check a side has no `PYTHONHASHSEED` unless
  its table sets one.
- **Caches.** A side keeps the word counts and the search index in two files
  below `<root>/.wiki/cache`, and declares their names: `word_counts.json` and
  `search.db`, v1's own, unless it states others. A side of the sides file
  states them in a `caches` table with the two keys `counts` and `search`. A
  table of another shape is refused: a key too few or too many, a value that is
  no plain file name, one name for both files, or a counts file under the name
  SQLite gives a write-ahead file of the index. The cache rule reads each side
  in its own files (Caches).
- **v1 sides.** The argv prefix of a v1 side is its venv's interpreter, `-P` and
  `parity/launcher.py`. The launcher runs the command line of the `wiki` package
  the interpreter imports, with `argv[0]` set to `wiki`. Its `describe` command
  runs `parity/facts.py`, its `judge` command `parity/judge.py`, its `tap`
  command `parity/tap.py` (Perturbation, Kinds), and its `points` command
  `parity/points.py` (Interpreters Run, Names; Character Tables). Only a v1 side
  has a tap or a `points` command.
- **Rust side.** The side named `rust` is the binary of a release build of the
  checkout that holds the harness, `target/release/wiki`, called by its resolved
  path. The harness builds nothing: `cargo build --release --locked` runs first,
  and a checkout with no such binary is refused. The side's identity is read
  from the checkout, not from the binary: the engine `rust`, the version the
  workspace's manifest states, and the commit `HEAD` holds. So a binary built at
  another commit, or under another version, fails every command it is given. Its
  cache files are `word_counts.v2.json` and `search.v2.db`, which v1 never
  opens. A sides file that declares a side named `rust` is refused.
- **Uncommitted edits.** The commit says nothing of an edit that is not
  committed: a binary carries the commit of `HEAD` whatever the tree held when
  cargo built it. Two rules hold the binary to the tree as it stands.
  - *Stale.* cargo lists what it built the binary from in
    `target/release/wiki.d`: the sources of the crates, their build scripts, the
    embedded files, and the files of the git folder that hold the commit; a
    listed folder stands for everything below it. A binary is stale when that
    file is missing, or when a listed path is gone or was written after the
    binary. Every command refuses a stale Rust side, with the command that
    builds it. These are the cases in which cargo builds again, so a build
    always clears the refusal, and a test file, which is no input of the binary,
    never causes one.
  - *Dirty.* The paths that differ from `HEAD`, changed, added or deleted, among
    `crates`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `wiki/_assets`
    and `wiki/skills`. A binary that is not stale is a build of its commit only
    when there are none. A gate whose engine is the Rust side exits 2 before a
    step runs when there is one (Gates). Every other command runs, prints the
    paths and records them as `dirty` with the Rust side in its result file, so
    a change can be tried before it is committed and no result passes for a
    result of the commit.
- **Identity.** A side with an identity gets `WIKI_TRACE=<file>` on every
  command, a fresh file outside the slot. Before it runs the command, the side
  appends one line of JSON to the file: `engine`, `version` and `build`. For a
  v1 side the launcher writes it, with the engine `python`, the package's
  version and the commit its checkout's `HEAD` holds, and takes the variable out
  of the command's environment. The Rust binary writes it itself, before it
  reads its arguments, with the engine `rust`, the workspace's version and the
  commit of the checkout it was built in, which its build script reads from
  git's files; a binary built outside a checkout writes an empty `build`. It
  writes the record only once its bundled SQLite has matched a row of a
  full-text table. A command that leaves anything but the expected record, once,
  is an `identity` difference: the side is not the engine it names.

## Snapshots

`prepare` clones the checkout once into `<work>/<label>/snapshot`, without the
folders git ignores outside every wiki (Left out, below), and hashes it. Every
tree a side runs on is a clone of that snapshot, placed at one path:

```text
<work>/<label>/
    snapshot/        the clone of the checkout
    slot/            where every side runs, one at a time
        tree/        a clone of the snapshot
        home/        HOME, with the git config
        cwd/         the neutral folder commands run from
    kept/<stage>/<run>/   a slot moved aside for a later stage, or by --keep
    failed/<check>/       the kept slots of a failed check of the self-check
```

- **Clones.** `cp -Rpc` on macOS (`clonefile`), `cp -a --reflink=auto`
  elsewhere. Files and folders keep their modes and modification times, so both
  sides see the same tree. The hand-edit check of `update` reads mtimes and
  `git status`, so both must match.
- **Left out.** The snapshot leaves out each folder that the repository's own
  ignore rules match whole, read under no config but the repository's own as a
  side's git reads them, when it lies outside every wiki root and holds none:
  build output and environments, which no wiki command reads and every tree
  would otherwise clone and scan. The roots are the corpus's own, which counts
  whether or not it holds a settings file, and each root whose settings file git
  lists; git lists no file of a nested repository. A folder on the way to one is
  made anew with its source's mode and times. The result names the folders under
  `snapshot_left_out`. A corpus whose wiki reaches into such a folder is
  refused, since a snapshot without it would show the wiki another tree: a page
  that links into it, its target joined onto the wiki root and onto the page's
  folder, with and without `.md`; a relative symlink below the root that leads
  into it; or a `links.external` entry that names it. A reach is judged where
  the file system resolves it: every symlink on it is followed, and a folder is
  known by its device and inode, so a reach spelled in another case on a volume
  that folds case is refused too. An absolute target names the live checkout,
  which keeps the folder. Each command refuses such a corpus before its first
  corpus runs, and the snapshot judges the checkout again as it copies it. A
  checkout with no `.git` leaves nothing out. Only `prepare` leaves anything
  out: the merge replay clones the repository alone, and the probe and the daily
  job copy a checkout whole.
- **Index.** A copy has new inodes, which makes every git index entry stale, and
  git would hash every tracked file on each call. Each clone therefore runs
  `git update-index -q --refresh` before the first command.
- **Refusals.** Each corpus of a run is checked before the first one is
  snapshotted. A checkout that is not a folder is refused, a symlink to one
  included: the copy of a link would point at the live folder. A checkout whose
  `.git` is a file or a symlink is refused: a linked worktree keeps its state in
  the main repository. A checkout with no `.git` is refused when the work folder
  lies inside a repository, because git would answer from that one. A work
  folder below a folder that holds `.wiki/settings.json` is refused: every side
  runs under a scratch home, so even the user's own `~/.wiki` reads as an
  enclosing wiki, and a command run from inside the snapshot's wiki would fail
  the same way on both sides. A `<work>/<label>` that exists is refused and left
  as it stood.
- **Swept folders.** A clone keeps its source's times, so its entries look old
  to a cleaner of temporary files. On a path the system sweeps, such as `/tmp`
  on macOS, a snapshot can lose old empty folders while a run is under way, and
  the runs on either side of the sweep then differ at `(baseline)`. Choose a
  work folder the system leaves alone.
- **Live repositories.** The harness runs no `git worktree` subcommand, no
  commit and no checkout in a clone. Its one git write is the index refresh. The
  merge replay checks out and merges in a repository of its own, which holds no
  file of the checkout's repository (Merge History).
- **Cold stages.** A stage marked cold removes `<root>/.wiki/cache` from its
  clone before the first command.
- **Links out of a clone.** A clone keeps the target of a symlink as it is
  written, so a write through a link that points out of the clone changes
  another tree: the live checkout, where the target is absolute. The harness
  writes four things into a clone: the settings file of a stage that sets one,
  the files of a perturbation, the copies of the caches a side is seeded with,
  and the caches it renames around a command of another side (Caches). Each path
  is resolved first, and a path that leads out of the clone is refused with an
  error; a side with no cache to copy or rename is refused nothing.

## Comparison

The harness scans the whole slot (the clone outside its top-level `.git`, the
home and the neutral folder) before the first command. After each command it
scans the folders a command can write in: the wiki root, each folder of the
clone that `links.external` names in the settings the command found, the home
and the neutral folder. After the last command it scans the whole slot again
(Scans).

- **Streams and exit code.** stdout, stderr (after the notice rule of Sides and
  the rule of printed names of Caches) and the exit code are compared as they
  are.
- **Manifest.** Each path has a type (`file`, `dir`, `link`, `other`), its
  permission bits, and for a file its size and sha256, for a symlink its target.
  After each command the two sides must hold the same manifest for every path
  either of them changed, outside `<root>/.wiki/cache`. The two manifests are
  also compared before the first command.
- **Touched set.** A path is touched when it was created or deleted, or when it
  is not a folder and its inode or mtime changed. The touched sets of a command
  must be equal, with each side's own cache files under v1's names (Caches). A
  file written again with the same bytes is touched and leaves the manifest
  unchanged, so the two rules see different things. The rule reads nothing but
  the inode number and the mtime. So a file that is removed and copied again
  with its source's mtime reads as untouched wherever the file system gives it
  the freed inode number back, as Linux file systems do.
- **Read-only commands.** `lint`, `update --check`, `read`, `match`, `map` and
  `search` may touch nothing outside `<root>/.wiki/cache`. This is checked on
  each side by itself. One path is allowed: where the wiki has no `.wiki` folder
  yet, a command that writes a cache makes that folder to put the cache folder
  in. The two sides are still compared on it, as on any path.
- **Allowed exit codes.** Two sides that fail the same way agree on everything,
  so each case names the exit codes it allows, and each side is checked by
  itself. A command that must succeed allows 0 (`update`, `new`, `map`, `read`).
  One that also reports through its exit code allows 0 and 1 (`lint`,
  `update --check`, `search`, `match`). A search for a word no page holds allows
  1, and a command built to fail allows 2. Any other code is an `unexpected`
  difference: the side did not run the command the case is built for.
- **Scans.** The first scan of a clone takes its digests from the snapshot for
  every file whose size, mode and mtime are the snapshot's. A later scan hashes
  a file again when its inode, size, mode, mtime or ctime changed; no write
  leaves the ctime as it was, so a write that puts the old mtime back is still
  seen. After the last command the whole slot is scanned by the same rule, and
  the tree must hold exactly what the commands left. A path outside the folders
  scanned after each command whose inode, size, mode or either time moved, a
  folder's included, is a `tree` difference at `(end)` of each run that moved
  it, even where both sides moved it alike, since no command of the matrix
  writes there; a file that came and went shows on its folder. A folder a
  symlink leads to is scanned at the end alone.

Each difference names the stage, the run that differs from the first run, the
case, an aspect and a detail:

| Aspect       | Meaning                                               | Detail        |
| ------------ | ----------------------------------------------------- | ------------- |
| `stdout`     | the bytes of stdout differ                            | empty         |
| `stderr`     | the bytes of stderr differ                            | empty         |
| `exit`       | the exit codes differ                                 | empty         |
| `tree`       | the manifests differ at a path                        | the path      |
| `touched`    | one side touched a path and the other did not         | the path      |
| `cache`      | the caches differ, or another side's file was changed | cache and key |
| `unmerged`   | a merge left a path unmerged in another way           | the path      |
| `wrote`      | a read-only command touched a path outside the caches | the path      |
| `unexpected` | a command ended with an exit code its case forbids    | the exit code |
| `notice`     | a side broke the notice rule of Sides                 | empty         |
| `identity`   | a side did not leave its identity record              | empty         |

The last four rows are checked on each run by itself, and the run they name is
the one that breaks the rule. Paths are relative to the slot, so a page reads
`tree/<root>/<page>`. The case is `(baseline)` for a difference before the first
command and `(end)` for a tree that does not hold what its commands left, or a
path moved outside the folders scanned after each command.

## Caches

An engine keeps two caches below `<root>/.wiki/cache`: the word counts and the
search index. Each side keeps them in files of its own and declares their names.
v1's are `word_counts.json` and `search.db`, which every side has unless it
declares others (Sides, Caches). SQLite keeps its write-ahead files beside a
database, under the database's name with `-wal` and `-shm`, and they go with it
in every rule below. A difference names a cache by v1's name for it, whichever
side's file it was read from.

The caches are compared before the first command and after every command in
which either side wrote anything.

- **Own files.** The cache rule reads each side in the files that side names,
  and holds both sides to one content: what v1's files hold.
- **Start.** A tree comes with the caches of whoever wrote it, under that side's
  names: a snapshot with those of the version in use on the wiki, a tree a stage
  left with those of the side that ran there. A side opens no file but its own.
  So before the first command of a stage, and before a replayed call, each cache
  is taken from the first side of the run that holds it and copied with its mode
  and time to the names of every other side, in place of what the tree holds
  there. Both sides then start from the same caches: a snapshot that holds
  caches is warm for both, a snapshot that holds a cache under both sides' names
  starts both from the first side's, and in `cross` each side reads what the
  other wrote, since `write` starts cold. A cache folder its owner cannot write,
  as a test of v1's leaves one, is opened for the copies and closed again with
  its time.
- **Other sides' files.** A command may change no cache file of another side,
  and never one of v1's unless v1 runs it. A file among them that a command
  touched or changed is a `cache` difference, `<file>: a file of another side`,
  on the run whose command did it; the rule is checked on each run by itself.
  The file list and the touched set leave those files out, so the write shows
  once.
- **Lent caches.** Under a partial engine v1 runs the cases the engine does not
  hold on the engine's clone (Partial Engine). That clone keeps one set of
  caches, under the engine's names. For such a case the harness moves them to
  v1's names, puts any file the tree holds under v1's names aside, and moves
  both back when the command has ended, with what it wrote. A cache then has one
  history on a clone, whichever side runs each command, and what v1 wrote there
  is compared in the engine's files.
- **Printed names.** An error may print the path of a cache file, and a side
  with names of its own prints its name where v1 prints v1's. On stderr each of
  a side's own files is read under v1's name where the stream prints the file's
  whole path: the cache folder of a wiki the command ran on, as given or with
  its links resolved, then the file's name, with the start or end of the stream,
  white space, a quote, a bracket, `,`, `;` or `:` on either side. The wiki is
  the case's in the matrix, each wiki the trees of a call declare before its
  command in the replay, and the command's in the merge history. Nothing else is
  renamed, so these still differ from v1's line: a path outside those folders or
  below another wiki, a path that ends in a folder's path, a relative path, a
  path below the file, and another file's name, such as the side's own name with
  a suffix. stdout is compared as printed, and the streams kept for a difference
  are the ones compared.
- **File list.** The paths below `<root>/.wiki/cache`, their types and their
  modes must be equal, and so must the bytes of its `.gitignore`. A side's own
  cache files are listed under v1's names.
- **`word_counts.json`.** The two files must hold the same keys with the same
  entries. A recorded `mtime` that equals the page's current mtime on its own
  side reads as "current"; any other recorded `mtime` is compared as it is. Two
  sides that wrote a page at different moments therefore agree, and a stale
  entry must be stale in the same way on both.
- **Form.** The file's bytes must be the form the Python engine writes for the
  value they hold: `json.dumps(value, indent=2, sort_keys=True)` and a newline.
  The two sides must agree on whether that holds.
- **Bytes.** Where the entries and the form agree, the bytes are compared too,
  as long as neither side has written a page in the stage and the stage started
  from the snapshot.
- **`search.db`.** The harness reads a copy of the database and its write-ahead
  files, never the files themselves. `meta` must be equal, and so must every row
  of `sqlite_master` (name, type, table and SQL text), which holds the tables,
  their columns and the tokenizer of the index. `files` is compared by path:
  `size` as it is, `mtime_ns` by the "current" rule. `notes_fts` is compared by
  path over all seven columns, without rowids, so the order of insertion does
  not count.

## Matrix

A stage is a list of commands that every side runs on one fresh tree. The matrix
has six stages:

| Stage      | Tree                                         | Commands                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| ---------- | -------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `pristine` | the snapshot                                 | `lint` plain, `--json`, `--full` and `--count`; `update --check` plain, `--full` and `--count`; `lint` and `update --check` scoped to each sampled folder; then `lint` and `update --check` from the wiki root, and `lint` from a sampled folder, with no `--path`.                                                                                                                                                                                                                                                                                      |
| `query`    | the snapshot, with the caches it holds       | `map` with each view option and scoped; `search` in text and JSON, with two terms, `--limit`, `--prefix`, `--raw`, `--tag`, scoped, with a word no page holds and with an invalid query; `match` in each output mode, with `--ignore-case`, `--all` and `--field`, scoped, for a line that is a fence alone, with no hit and with an invalid pattern; `read` of the root index, a folder, a refused folder if the sample names one, a missing page, each sampled page, and line, word and character slices of one, and a slice of it with neither bound. |
| `write`    | the snapshot without `<root>/.wiki/cache`    | `search` and `map` (both caches built from nothing), `update`, `update --check`, `new` at the root, under a sampled folder and under a refused folder if the sample names one, `update --check`, `lint`, `map`, `search`.                                                                                                                                                                                                                                                                                                                                |
| `full`     | the snapshot                                 | `update --check --full`, `update --full`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `scoped`   | the snapshot                                 | `update --check`, `update`, `update --full` and `update --check` of the first sampled folder that is not refused; from inside it, `update --check` and `update`; from the wiki root, `update` of it; then `update --check` and `lint`.                                                                                                                                                                                                                                                                                                                   |
| `cross`    | each tree that `write` left, caches included | `map`, `search`, `lint`, `update --check`, `update`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |

- **Runs.** A stage that starts from the snapshot has one run per side. `cross`
  has one run per pair: each side on the tree each side left, so each engine
  reads the caches the other wrote. Every run is compared with the first. The
  side of a clean check (Self-Check, Where it runs) is v1 against itself apart
  from the others: in `cross` it runs on the first side's tree and its own, and
  only the first side runs on its tree, so each other side is compared on the
  runs it would have without it.
- **Sample.** The folders, pages and words a matrix names are drawn from the
  snapshot with a seeded generator, so one seed and one tree give one matrix. It
  takes up to four top-level folders and two second-level folders, and up to six
  pages from folders that hold an index. Dot folders, symlinks and names that
  start with a dash are not drawn.
- **Words.** A search or a match compares more than "no match" only when it
  finds something, so each word comes from the text its command reads. The
  sample reads the head of the pages that carry a `name` field (the wiki writes
  one on every page it manages), in a drawn order, until it holds: two words of
  one page's body (the search terms, so the two-term search can find that page);
  a body word of a page below the first sampled folder (the scoped search); a
  word of a `desc` field (`match --field desc`); a word of a `name` or `tags`
  field (`match --field name,tags`); and a body word and a tag of one page with
  tags (`search --tag`). A word is a whole run of five or more ASCII letters.
  Where the wiki holds no such word, the command takes a body word instead and
  the sample in the result file shows the gap.
- **Found nothing.** Every search and match is built to find something, except
  the two for a word no page holds, the two that are invalid, and the match for
  a line that is a fence alone (`^-{3}$`), which a body finds only where it
  holds a rule: the block's own fences are no part of the body. One that exits 1
  on every run is printed as `found nothing` and listed under `no_hit` in its
  stage of the result file. It is no difference, but a clean run with such a
  line compared less than the matrix names.
- **Where commands run.** From `<slot>/cwd` with `--path <root>`, except the
  group at the end of `pristine` and three cases of `scoped`, which run from
  inside the wiki.
- **Left out.** The matrix has no `--help` call and no usage error. Their layout
  belongs to the version of the argument parser, not to the engine.
- **Refusals.** Three cases are built to fail: an invalid search query, an
  invalid match pattern and a page that does not exist. A sampled folder or page
  the wiki refuses on both sides (a name its policy rejects, a folder its
  settings exclude) compares only the refusal, so it is an `unexpected`
  difference and the run does not pass; another `--seed` draws another sample.
- **Refused folders.** Whoever puts a folder into the tree that holds no index,
  under a name the wiki takes no folder below, names it to the draw, and the
  sample lists the ones it drew under `refused`. Five of the seven scoped
  commands run on such a folder, and two are refused: `read` of it, which finds
  no entry, and `new` below it. So the scoped cases (`lint` from inside, `map`,
  `search`, `match`, `read`, `new`) run on the first sampled folder that is not
  refused, and the scoped word is drawn below that folder. Where the sample
  names a refused folder, `read` of the first of them and `new` below it run as
  two more cases, built to fail, and that `new` may write nothing. A run then
  compares the two refusals wherever the sample holds such a folder, first or
  not, and loses no scoped case to it. A sample whose folders are all refused
  has the two refusals and no other scoped case, and no `scoped` stage. The
  scoped `lint` and `update --check` of `pristine` run on every sampled folder,
  refused or not. The draw finds no refused folder by itself; a perturbation
  names the folders it adds that way (Perturbation, Names), and the harness asks
  git which top-level and second-level folders the repository's own ignore rules
  exclude before the draw. Every side refuses such a folder as a scope, so the
  sample lists it under `ignored` as well as `refused`, and its `lint` and
  `update --check` in `pristine` are built to fail too.

## Partial Engine

A second engine arrives one command at a time. `--engine NAME` in `matrix`,
`fixtures`, `perturb` and `merges` names a side that holds the ported commands
alone (CLI Suite, Ported Commands), and the harness hands it no other.

- **Routing.** A case goes to the engine when an entry of the ported commands
  takes its wiki arguments, by the dispatcher's rule (CLI Suite, Dispatcher):
  with `update --check` listed, `update --check --full` is the engine's and
  `update --full` is not. v1, the run's first side, runs every other case on the
  engine's own clone, under v1's own variables, notice rule and identity. So the
  tree and the caches a later case of the engine reads are those v1 left there,
  as on a wiki where the commands of both versions are in use.
- **Compared.** Every case is compared as before: the engine's run against v1's,
  by the rules of Comparison and Caches. A case v1 ran on both clones is v1
  against itself; it shows a difference where an earlier case of the engine left
  another tree or another cache than v1's.
- **One thread.** The run of the engine on one thread is a partial run too.
- **Counts.** The result file names, for every case of every run, the side that
  ran it; for every stage, how many cases the engine took (`took`) and the cases
  it left to v1 (`left`); and the ported commands the run read. The run prints
  one line for each stage, `<stage>: <engine> took 5 of 14 cases`. A stage in
  which the engine took no case is printed as
  `<stage>: not compared: <engine> took none of 14 cases`: every side ran v1
  there. A loop of the perturbation prints these lines once, summed over its
  trees and seeds.
- **Unused.** A corpus, a family or a perturbed tree on which the engine took no
  case at all proved nothing about it. The run prints `unused` for it and exits
  1, as the CLI suite does for a side no test called.
- **Nothing ported.** A run exits 2, before it writes anything, when the list
  names none of the commands its cases name: `lint`, `update`, `map`, `search`,
  `match`, `read` and `new` for the matrix, the fixture families and the
  perturbation; `_merge` and `update` for the merge history.
- **Whole sides.** The list is read for `--engine` alone. `matrix --a --b`, the
  self-check, the registry check and the interpreters run hand each side every
  case, and so does every run to v1 under the second hash seed of a clean check.
  So does an `--engine` that is a v1 side of `parity/oracle.toml`, such as
  `alt`: it holds every command of v1, the list states what the port holds, and
  such a run records no list and prints no count.
- **Cost.** An engine's run takes v1's time for every case the engine does not
  hold, on each of its two runs, so a partial run costs more than a run of v1
  against itself until most commands are ported.

## Fixture Families

A fixture family is a checkout the harness writes from nothing: a small wiki
that holds one kind of input the corpora lack. `python -m parity fixtures`
writes the families and runs each as a corpus. The generator is
`parity/fixtures.py`.

- **Base.** Every family starts from one converged wiki, as the Python engine
  leaves one: three folders with their indexes and pages, of which one is named
  for the family and holds an index and one page.
- **Own files.** The family's own files lie in its folder, as a person adds
  them: with no row in any index, and most with no name and no stamp. So the
  read-only commands report on input that no engine wrote, and `update` has to
  take it in.
- **Depth.** The matrix sample draws folders of the first two levels for its
  scoped commands, so each of those is a folder a command can be scoped to. A
  folder the wiki excludes or refuses lies at the third level or below.
- **Same on every host.** A family has the same bytes on every host, and every
  path has one fixed modification time, but for the files a family dates itself,
  each at a fixed time of its own. Files and folders are made under one fixed
  umask, so their modes are the same too; a symlink has the mode its platform
  gives one. The tree is committed under a fixed identity and date, so the
  commit is the same wherever git stores the names as they are written. On macOS
  git composes a decomposed name, so the commit of `names` there is another than
  on Linux. A family may be a plain folder with no repository.
- **File system.** A family may need a file system that keeps two names which
  differ only in case, a name that is no valid UTF-8, or a modification time
  before the epoch. The generator asks the file system of the work folder. With
  no `--family`, a family it cannot hold is left out: the run prints its name,
  and every result file lists it under `left_out`. A named family that cannot be
  written ends the run with exit 2, and so does any family that cannot be
  written under `--every`.
- **Stages.** A family runs the stages of the matrix (Matrix), then stages of
  its own, whose commands name its pages. The stage `fixture` starts from the
  snapshot: `lint --json`, `update --check --full`, a `read` of each page the
  family names, `update --full`, `update --check`, `lint --json`, `lint --full`,
  `map`, the same pages again, and a `match --lines` and a `search --json` for a
  word that the family's own pages hold.
- **Alone.** The matrix is built for a wiki that `update` takes: a refusal there
  is an `unexpected` difference. A family whose wiki `update` refuses runs its
  own stage alone, and each of its cases names the exit codes it allows.
- **Sides.** With no `--engine` both sides are v1, under `PYTHONHASHSEED=1` and
  `PYTHONHASHSEED=2`, and a command the registry excuses fails the run, as in
  the self-check. With one, the runs are v1, the engine, and the engine with
  `WIKI_THREADS=1`, the engine takes the cases of the ported commands (Partial
  Engine), and what the registry excuses passes.

| Family           | Holds                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| ---------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `frontmatter`    | A page for each way a block fails to be a mapping of fields: empty, a sequence, a scalar, a key that is no scalar, a key twice, a key that is an alias, a key twice in a nested mapping, collections nested 101 deep, and one page for each error of the YAML reader (a colon in a plain value, a key with no space, a reserved first character, a tab line, an open flow sequence, a value with no key, an anchor twice, an alias to nothing, a control character, an escape past the last code point, a lone surrogate escape, a byte order mark on a later line, a second document, an open quote). Well-formed blocks that only the line readers and writers meet: folded and literal scalars, quoted keys, comments with a document end, `title: null`, a tag and an anchor. Files whose trouble lies around the block: no closing fence, a byte order mark first, an indented fence, CR LF line ends, no block, and a rule that reads as a fence. Three indexes: one with a block no reader takes, one with no bytes, one with no delimiter. |
| `names`          | Names that are not ASCII, in both normal forms, and names the naming policy rejects. A page beside a folder of its name. Symlinks to a page, to a folder, to nothing and out of the wiki. A page `X.md` beside a file, a symlink and a gitignored file named `X`, and `readme.md` beside `Readme`. Links that spell a page as its file is, and in another case. Whether a sibling or such a link is found turns on the file system, so the family's results differ between hosts, and the sides must agree on each.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `nested`         | Two wikis declared inside the wiki: one with a root index and a page, one with a page and no index. It runs alone. v1 reports each inner root, serves its pages, and exits 2 on `update`, on `update --check` and on a command run from inside an inner wiki.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `links`          | A wiki whose settings name four folders beside it: another wiki, with an exclude pattern, a gitignored folder, a hook and a link folder of its own that names the wiki back; a folder inside that wiki; a plain folder; and an absent one. A page links into each, out of every folder, back into the wiki through `./` and `../`, and through a symlink to the other wiki's folder; its index lists rows that a symlink, an exclude pattern and the fence each take out. The other wiki's hook ends any run that loads it, and v1 never does.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `stamps-zone`    | A timestamp policy with a named zone and a format of literal text, every supported directive but `%%`, and `%z`. Pages with stamps in that form, in the default form, in no form, on one field only and in quotes, and a page with no block.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `stamps-literal` | The same pages under a format with literal text and `%%`, and no zone.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `control`        | A page whose file name and body hold a color sequence, a title sequence that a bell ends, a unit separator and a delete; a page whose desc holds the same as YAML escapes; and an index whose rows hold a unit separator before a row, behind its colon, inside its desc and at its end. Its own stage runs twice: `fixture` under the built environment, and `fixture forced` with `NO_COLOR=1`, `CLICOLOR_FORCE=1` and `TERM=dumb` on every side.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `plain`          | A wiki outside any repository, with 5,001 files in a folder an exclude pattern names. An engine lists them all for git, which ends outside a repository before it has read the list.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `linux`          | Two pages and two folders that differ in case only, with links in each case and in a third. Three names that are no valid UTF-8, each where no engine reads it as a name: in a folder an exclude pattern names, in a gitignored folder, and as a gitignored file in a managed folder. It needs a file system that keeps case and bytes.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `epoch`          | Two pages modified near the epoch, one 5.003945007 s after it and one 1 ns before it, where a build of the interpreter that fuses the sum of the seconds and the nanoseconds into one multiply-add reads another `st_mtime` than one that rounds twice; `map` writes each to the counts cache. It needs a file system that keeps a time before the epoch.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |

### Refused Trees

The generator also writes four trees that are no differential fixtures: each
holds one name that is no valid UTF-8 where v1 reads it as text, and a second
engine refuses the tree (registry entry D4). Only the tests write them: no run
compares on them, and `fixtures` exits 2 when `--family` names one. They need a
file system that keeps bytes. The tests in `parity/tests/test_fixtures.py` hold
v1 to this table on Linux. What the entry says of v1 holds on the first two
trees; on the other two v1 runs, and the refusal is the second engine's own.

| Tree              | The name                                    | v1                                                                                                                                                                                                                                                                                                                                                           |
| ----------------- | ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `refused-page`    | a page of a managed folder                  | `update` exits 0: it gives the page no row, and writes the page's `name` with the byte spelled as the escape `\udcXX`. `lint` then reports that block as invalid YAML, in a JSON document that holds the byte itself and so is no valid UTF-8. `search` exits 2 with the text of a codec error.                                                              |
| `refused-folder`  | a managed folder                            | The same for the page inside it. `update` exits 2 with the codec error where it would write the folder's index, with the pages before it already written.                                                                                                                                                                                                    |
| `refused-pattern` | a page that only an exclude pattern removes | The pattern is matched against the name as text, and every command runs as on a wiki without the page.                                                                                                                                                                                                                                                       |
| `refused-file`    | a file of a managed folder that is no page  | `update` exits 0: it names the skip, gives the file no row, and changes no file, because a file that is no page gets no `name`. A second `update --check` finds nothing to do, and `search` runs. `lint` exits 1 on every run with one issue, the invalid name, and no invalid YAML, in a JSON document that holds the byte itself and so is no valid UTF-8. |

## Scale Fixtures

A scale fixture is a converged wiki of tens or hundreds of thousands of managed
files, which times an engine at sizes no corpus reaches.
`python -m parity scale --files N --seed S --work DIR` writes one as the
checkout `DIR/scale-N-S`, whose wiki root is `wiki`; the generator is
`parity/scale.py`. No run compares on a scale fixture. It is for timing the Rust
engine on the dev machine, under the work root, where a fixture is written once
and kept; the one fixture CI writes is the small one of the system-call count
(System-Call Count).

- **Converged.** The wiki is as the Python engine leaves one: every folder has
  its index, every index the row of each folder and page in it, sorted by label,
  and every page its name, desc and stamps. v1's `update --check` finds nothing
  to do and `lint` nothing to report, which the tests hold at a small size.
- **Size.** It holds exactly `N` managed files, an index or a page: a folder for
  about every nine of them (`PER_FOLDER`), the tree grown breadth first with one
  to six children to a folder, and the pages shared out among the folders by a
  weight drawn for each.
- **Text.** Every name and text is drawn from a vocabulary of invented words: a
  name is one or two words, a desc a short sentence, and a body a heading and
  two to five paragraphs, three bodies in ten ending with a link to a page of
  the wiki by its full name. No text comes from a wiki.
- **Same from one seed.** The same `N` and seed give the same bytes, the same
  modification time at every path and the same commit on every host, as a
  fixture family does (Fixture Families), and another seed another tree.

## System-Call Count

A time needs a quiet machine, and a stage that lost its threads or a subprocess
run for each file can hide in a time's spread. A count of system calls needs
neither: an extra stat, open or child for each managed file is one call more a
file on any host. `python -m parity syscalls --work DIR` runs the Rust side's
`lint` and `update --check` on a scale fixture under `strace -c -f` and holds
each count to the record in `parity/syscalls.toml`; the module is
`parity/syscalls.py`. CI's `syscalls` job runs it on Linux, the one platform
with strace.

- **Fixture.** The scale fixture the record names by size and seed (Scale
  Fixtures), written below the work folder: the same bytes and the same commit
  on every host. Both commands exit 0 there, as on any converged wiki.
- **Run.** The binary of a release build of the checkout (Sides), in the
  environment every side runs in (a scratch home, git's folder first on `PATH`,
  no system git config) with the clock its own, at the default thread count.
  strace and git are found on the harness's `PATH`. `strace -f` follows the
  threads and the git children, so a count holds the calls of git too.
- **Count.** The calls of every row of strace's table, but for the calls whose
  number turns on timing rather than on the work (`UNSTEADY`): a thread's wait
  and yield (`futex`, `sched_yield`), the polls of a child and the pauses
  between them (`wait4`, `waitid`, `nanosleep`, `clock_nanosleep`), and the
  memory the allocator maps (`mmap`, `munmap`, `mprotect`, `madvise`, `mremap`,
  `brk`). The children are the `execve` calls that succeed, less the run's own:
  a failed one is a folder of `PATH` searched in vain.
- **Judge.** A command fails when its calls lie more than the record's allowance
  a file above or below the record, when it starts a child more or fewer than
  the record, or when the record holds no count of it. The allowance is 0.05
  calls a file: a call more for each file fails, and so does one for each
  folder, about one in nine files of the fixture. A count below the record fails
  too, with a line that says to record it again, since a record above the count
  leaves the next rise that much room. `--write` records what it counted. Exit 0
  when every count holds, 1 when one moves or has no record, 2 when the side is
  not built, a command does not exit 0, or strace or git is not on `PATH`.
- **Record.** The counts are those of CI's runner (x86-64, `ubuntu-latest`),
  copied from what the job prints; the job prints its git's and strace's
  versions first. A count holds git's calls, so a new git on the runner's image
  can move one either way: that is a new record, not a defect. The allowance is
  set from the spread of several runs of the job on the runner, and stays below
  a call a folder: a call whose number moves from run to run joins `UNSTEADY`
  instead of widening the allowance.

## Perturbation

The corpora and the example wiki are converged: `update` writes almost nothing
there and `lint` reports almost nothing. A perturbation changes a tree by a
seed, the way hands, tools and merges change a wiki, so that the read-only
commands have something to report and `update` something to take in. The fixture
families are not converged: most hold malformed pages by design, and show kinds
with no perturbation at all (Kinds, Limits). `python -m parity perturb` perturbs
trees and runs each as a corpus. The operators are in `parity/perturb.py`. A
perturbation runs no engine: it edits files, and what the engines make of the
edits is what the run compares.

- **Seed.** One seed, one tree and one path for the wiki to stand at give one
  perturbation, byte for byte. Each operator draws from a generator of its own,
  seeded with the seed and the operator's name, so a new operator moves no
  other's draws. The seed is also the seed of the matrix sample.
- **Every operator, every tree.** Each operator applies once or twice on every
  tree; the seed draws how often and where. The one operator that needs a
  repository is left out on a tree without one.
- **What an operator draws.** A page, an index or a folder that the engine
  manages, as far as the files say: a page with a closed block that carries a
  `name`, an index with such a block, a delimiter and a row, and a folder whose
  index has a closed block. Each has its row in the index of its folder, and
  that folder its row in the index above, up to the root: a converged wiki lists
  what it manages, and a file that its settings exclude or that git ignores has
  no row. An index may still list a symlink, or a page an exclude pattern or git
  takes out, and a change to that row shows nothing: a row an operator changes
  or takes out names such a page or folder, or a file that is no symlink. The
  operators that rewrite a block, a body under a kept stamp or a row each take a
  file that no other of them has taken. Those that add a link to a body or a row
  to an index draw among all, and their changes add up. A tree that runs short
  gets new pages and folders, in the form the engine writes under its default
  settings. Dot folders, symlinks, a wiki declared inside the wiki and names
  that open with a dash are never drawn, and neither is a folder whose index is
  a symlink, with its pages. A file is read and written with its line ends and
  its bytes as they are.
- **Writes.** Every file a perturbation writes goes through one function, which
  refuses a path that leads out of the checkout (Snapshots, Links out of a
  clone). The wiki root is checked the same way, before a folder is renamed or
  an index deleted. A wiki whose settings file, settings folder or top
  `.gitignore` is a symlink out of its checkout therefore cannot be perturbed:
  the tree ends in an error under every seed.
- **Names.** A name the perturbation makes is `perturbed` and a number, which
  the default naming policy and one that asks for identifiers both take. The two
  invalid names end in `[`, which is link grammar and so denied by every policy.
  v1 reads a page under such a name like any other page. The folder comes with a
  page and no index: `lint`, `update --check`, `map`, `search` and `match` run
  when they are scoped to it, and `read` of it finds no entry and exits 2.
  `update` gives the folder an index and its page a block, and gives the folder
  no row in the index above. `new` refuses a folder below such a name with exit
  2, before `update` and after it. A perturbation lists these folders, and a
  test holds v1 to the two refusals.
- **Order.** A folder is renamed first, before anything else is drawn. An index
  is cut short next, and no later operator adds to its folder: an index that was
  cut takes no row, so a file added beside it would show less than its operator
  names.
- **Times.** v1 reads a page that git holds with its `updated` stamp, and whose
  text differs from the committed one, as edited since the stamp, and restamps
  it. It makes one exception: a page last written in the period its stamp names
  under the wiki's timestamp policy (a second, or a day under a date format), or
  within 60 seconds after the instant the stamp names, was written by the run
  that stamped it. A perturbation sets the modification time of every file it
  writes. The default is one of two fixed times, 2001-09-09 and 2033-05-18,
  which the seed draws: both lie far from any stamp a wiki holds, so v1 restamps
  at either. `dirty-edit` also leaves a page at a time its stamp covers: the
  instant the stamp names under the wiki's own format and zone, plus 0 to 58
  seconds, which the seed draws. A time an operator gives a file stays with the
  file, whatever a later operator adds to it.
- **Three trees.** The operators without a stage leave the tree `edited`. Two
  more trees come from it, each by one staged operator: `unindexed`, where every
  index is deleted and `update` builds each again, and `conflicted`, where a
  page and an index end in merge conflict markers and `update` refuses. A stage
  of the perturbation makes its change on every tree it runs on, before the
  first command, and every file of such a tree is hashed at the first scan.
- **Corpus mode.** `perturb corpus` snapshots a corpus, perturbs the snapshot
  and runs the stages of the matrix (Matrix) on the edited tree, then the stages
  `unindexed` and `conflicted`. The matrix's search by tag names the
  perturbation's tag, where its own sample could have drawn a tag the wiki held
  before. The folders under an invalid name are named to the draw as refused
  (Matrix, Refused folders), so a run whose sample holds one compares the two
  refusals. It runs once for each corpus, under a fresh seed that the result
  file records, or under the seed `--seed` names.
- **Loop mode.** `perturb loop` runs many seeds on small trees, each seed on
  each tree, several at once. In place of the matrix it runs the short stage
  `edited`, then `unindexed` and `conflicted`. With no `--corpora` the trees are
  the repository's example wiki, `hello`, as a committed checkout of the files
  git tracks there, and the fixture families `update` takes: a family that runs
  alone is no tree of the loop, and no stage of a family's own runs, since it
  names pages the perturbation may have moved. With `--corpora` each tree is the
  wiki of a corpus, copied into a small repository of its own: the wiki at the
  path it has in its checkout and the `.gitignore` from the top of that
  checkout, in one commit. A loop snapshots its tree once for every seed, and a
  wiki may lie in a checkout many times its size. The copy leaves behind the
  history, the checkout's other folders and whatever git holds of the wiki's own
  files, so a loop on a corpus proves less about that corpus than corpus mode
  does.
- **Seeds.** `parity/seeds.toml` is the committed list: the seeds that every
  pull request runs on the small trees. A list is refused when it holds a key
  other than `seeds`, or when `seeds` is not a list of whole numbers from zero
  up, each once, with at least one. A fresh seed is a whole number below 2^32,
  and a run prints its fresh seeds before it runs a tree, so a run that ends in
  an error can be run again.
- **Sides.** With no `--engine` both sides are v1, under `PYTHONHASHSEED=1` and
  `PYTHONHASHSEED=2`, and a command the registry excuses fails the run. With
  one, the runs are v1, the engine, and the engine with `WIKI_THREADS=1`, the
  engine takes the cases of the ported commands (Partial Engine), and what the
  registry excuses passes. A tree on which the engine took no case under a seed
  has an `unused` finding.

| Stage        | Tree                                         | Commands                                                                                                                                                                                                                                                                                    |
| ------------ | -------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `edited`     | the perturbed snapshot, in a loop            | `lint --json`, `lint`, `update --check --full`, `map`, a `search --json` and a `match --lines` for the word the perturbation's own text holds, a `search --tag` for a word and the tag of a page it tagged, a `read` of a page it edited, `update --full`, `update --check`, `lint --json`. |
| `unindexed`  | the perturbed snapshot without any index     | `lint --json`, `update --check --full`, `update --full`, `update --check`, `lint --json`, `map`.                                                                                                                                                                                            |
| `conflicted` | the perturbed snapshot with conflict markers | `lint --json`, `update --check` and `update`, which both must exit 2, `map`.                                                                                                                                                                                                                |

| Operator            | Change                                                                                                                                                                                                                                                                                               | Notice kinds it names    | Issue kinds it names     |
| ------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------ | ------------------------ |
| `rename-folder`     | renames an indexed folder below the root, with all it holds                                                                                                                                                                                                                                          | `link_add`               | `requires_update`        |
| `truncate-index`    | cuts an index short, inside its block or before it                                                                                                                                                                                                                                                   | `index_truncated`        | `truncated_index`        |
| `dirty-edit`        | adds a paragraph to two pages and leaves their stamps: pages that git holds with those stamps, where they are left. One gets a time far from its stamp and names the kind. The other gets a time its stamp covers and names none: v1 must leave its stamp. The seed draws which takes its page first | `restamp`                |                          |
| `strip-frontmatter` | takes the block off a page                                                                                                                                                                                                                                                                           | `page_adopt`             | `bare_page`              |
| `blank-stamps`      | leaves both stamps of a page with no value                                                                                                                                                                                                                                                           |                          | `requires_update`        |
| `shuffle-keys`      | puts the fields of a page's block in another order                                                                                                                                                                                                                                                   |                          | `requires_update`        |
| `add-tags`          | gives a page two tags, one of them the perturbation's own, so a search by tag finds a page                                                                                                                                                                                                           |                          |                          |
| `missing-desc`      | puts the placeholder `...` in place of a page's desc                                                                                                                                                                                                                                                 | `desc_missing`           |                          |
| `long-desc`         | gives a page a desc of more than 500 characters                                                                                                                                                                                                                                                      | `desc_long`              |                          |
| `bare-file`         | adds a page with no block                                                                                                                                                                                                                                                                            | `page_adopt`, `link_add` | `bare_page`              |
| `crlf-file`         | adds a page whose lines end in CR LF                                                                                                                                                                                                                                                                 | `crlf_notice`            |                          |
| `other-file`        | adds a file that is no page                                                                                                                                                                                                                                                                          | `link_add`               |                          |
| `stale-link`        | adds a link to a page that does not exist to a body                                                                                                                                                                                                                                                  | `link_stale`             |                          |
| `directory-link`    | adds a link that names a folder, not its index, to a body                                                                                                                                                                                                                                            |                          | `directory_link`         |
| `absolute-link`     | adds a link to a page by its absolute path, as the wiki stands when the commands run, to a body                                                                                                                                                                                                      |                          | `absolute_link`          |
| `outside-link`      | adds a link that leaves the wiki to a body                                                                                                                                                                                                                                                           |                          | `outside_link`           |
| `region-marker`     | adds the end of a region that never started to a body                                                                                                                                                                                                                                                |                          | `region_marker`          |
| `invalid-page`      | adds a page whose name ends in `[`                                                                                                                                                                                                                                                                   | `name_skip`              | `invalid_page_name`      |
| `invalid-folder`    | adds a folder whose name ends in `[`, with a page inside                                                                                                                                                                                                                                             | `name_skip`              | `invalid_folder_name`    |
| `drift-row`         | changes the desc of a row of an index: a row whose page the engine manages and has a desc of its own, which the engine writes over the row's                                                                                                                                                         | `desc_overwrite`         | `requires_update`        |
| `drop-row`          | takes a row out of an index: a row whose entry stands and the engine manages, so the engine adds it again                                                                                                                                                                                            | `link_add`               | `requires_update`        |
| `twice-row`         | adds a file that is no page and two rows for it, each with a desc of its own; the engine keeps the last                                                                                                                                                                                              |                          | `requires_update`        |
| `broken-row`        | adds a row for a page that does not exist to an index                                                                                                                                                                                                                                                | `link_prune`             | `broken_link`            |
| `symlink-row`       | adds a symlink to a page, and a row for it                                                                                                                                                                                                                                                           | `symlink_skip`           | `symlink_link_target`    |
| `excluded-row`      | adds a page, a row for it, and an exclude pattern that names the page to the wiki's settings, which it makes if absent                                                                                                                                                                               | `exclude_skip`           | `excluded_link_target`   |
| `gitignored-row`    | adds a page, a row for it, and a pattern that names the page to the `.gitignore` at the top of the checkout; needs a repository                                                                                                                                                                      | `gitignore_skip`         | `gitignored_link_target` |
| `file-modes`        | blanks a page's stamps and adds a file that is no page to a folder, and gives the page and the folder's index each a mode the seed draws (0600, 0640, 0664 or 0755), which `update` keeps as it writes them again                                                                                    | `link_add`               | `requires_update`        |
| `delete-indexes`    | deletes every index; staged, on `unindexed`                                                                                                                                                                                                                                                          | `index_create`           | `missing_index`          |
| `conflict-markers`  | ends a page and an index in the lines a merge leaves around a conflict; staged, on `conflicted`                                                                                                                                                                                                      |                          | `conflict_markers`       |

### Kinds

A perturbation is held to what its operators name: a change that does not show
its kind compares less than the table says.

- **Tap.** A command line prints the text of a notice and not its kind. So the
  tap of the reference side (`parity/tap.py`) runs `lint` and then `update` on
  the wiki inside v1's interpreter, as the command line runs them, and prints
  the kind of each issue and of each notice they met, each notice once more as
  its kind and its text, the path of each file `update` restamped as edited
  since its stamp, and the text of the error if `update` refused. It runs once
  on each of the three trees: a fresh clone of the snapshot at the path every
  side runs at, changed as the tree's stage changes it. The tap writes to that
  clone, and no run is compared on it.
- **Named kinds.** Each change names the kinds it put into its tree, where the
  table says it does. A named kind that the tap does not meet on that tree is a
  `kind` finding, and the run fails: the operator did not do what it names. A
  kind is named only where the change by itself shows it: `lint` does not judge
  the stamp of a hand-edited page, so `dirty-edit` names no issue.
- **Covered stamps.** A page that `dirty-edit` left at a time its stamp covers,
  and that git holds with that stamp, must not be among the files the tap's
  `update` restamps. One that is restamped is a `stamp` finding: the harness and
  v1 read the stamp, the format or the zone differently.
- **Tag.** `add-tags` names no kind, so the search holds it. Every run searches
  by the perturbation's tag, for a body word of a page it tagged: a loop in the
  stage `edited`, a corpus in the matrix. A search by that tag that finds no
  page on any side is a `tag` finding. Any other search that finds nothing is
  printed and fails nothing, as in `matrix`.
- **One home.** The kinds the operators name are exactly the kinds whose home in
  `parity/kinds.toml` is `perturbation`. A run exits 2 on a list that gives a
  kind that home and no operator names it, and on an operator that names a kind
  whose home is a test.
- **Whole run.** A run that names no tree (no `--corpus`, no `--family`) also
  holds the kind list to what its trees showed: a kind whose home is the
  perturbation and that no tree of the run shows is a `kind` finding.
- **Compared kinds.** The tap runs on a tree no side is compared on, so the
  kinds it meets say what v1 makes of a tree and nothing of a second engine. A
  run with an engine therefore also records which kinds the cases the engine ran
  showed, by what v1 printed there, which an engine that shows no difference
  printed too. A `lint --json` case shows the kind of every issue and of every
  note its document names. An `update` case with `--full`, which prints every
  notice, shows a notice by its text: the tap prints each notice it met on a
  tree with its kind, and a line of the case's stderr that is that text shows
  the kind, under `--check` the text that words the change as pending. The tree
  is the one the case's stage is named for, or the edited tree for every other
  stage. No other case shows a kind: a condensed `update` prints counts. A kind
  an operator named in a tree of the run that no such case of the run showed is
  a `kind` finding, `no compared case of the run shows it`, and the run exits
  with code 1. The rule holds a run to the trees it ran, so it stands for a run
  of one corpus too; on every tree with a repository the named kinds are the
  kinds whose home is the perturbation. An engine that holds neither `lint` nor
  a dry run of `update` shows no kind, and such a run fails on each. The result
  file of a tree lists the kinds its cases showed under `compared`, and
  `perturb.json` those of the whole run.
- **Limits.** A wiki whose settings make a stale link an issue shows
  `link_stale` as an issue, and the notice the operator names is then a finding.
  No corpus and no small tree has such settings. A kind that a tree shows before
  it is perturbed is not held to the operator there: the tap meets it whatever
  the operator did. Most fixture families show such kinds (`control`,
  `frontmatter`, `names` and the two `stamps` families among them); the example
  wiki and the corpora show none. A kind that several operators cause is not
  held to each of them by a run either: `restamp` shows wherever an operator
  changes a file git holds and leaves its stamp. A test applies each operator
  alone on a converged wiki and holds it to the kinds it names. A stamp in
  quotes, or one that runs over several lines, is not read: `dirty-edit` then
  leaves both pages far from their stamps.

## Formatter Fixed Point

A wiki in a repository whose hooks run a Markdown formatter has two writers:
`update` and the formatter. They settle when `update` reads back what the
formatter made of a file and writes it again only to stamp it.
`python -m parity mdformat` holds each side to that on each corpus. The
formatter does not run again after `update`: a restamp changes only `updated`
lines of the frontmatter, and the formatter keeps a frontmatter block as it
stands. The formatter is this repository's own hook (`.pre-commit-config.yaml`):
`mdformat` with `mdformat-gfm`, `mdformat-gfm-alerts` and `mdformat-wiki`, run
with `--wrap 80 --number`.

- **Formatter.** It runs from a venv of its own, below
  `<work>/mdformat/formatter`, which the run makes with uv from the interpreter
  of the oracle side and fills with exactly the packages
  `parity/constraints/mdformat.txt` pins. It never runs from the harness's
  environment, and never in a checkout: only on a clone, isolated from the
  variables of the caller, from a folder outside the tree. A driver
  (`parity/formatter.py`) formats every file it is handed in one process, each
  as the hook's command line formats it, and answers for each by itself. The
  formatter refuses a file whose output renders otherwise than its input, or
  that is no UTF-8, and leaves it as it was; the result lists such a file, which
  fails nothing. A `.mdformat.toml` in the tree applies, as it does under the
  hook.
- **Files.** The formatter takes every regular `.md` file below the wiki root,
  outside dot folders. A symlink is left out, as the hook leaves it out.
- **Answers kept.** The formatter's answer for a file depends on the file's path
  and its bytes alone: it reads its settings from the folders above the file. A
  run keeps each answer by the path and the digest, so a tree of the same corpus
  that holds the same file again, at the path every side runs at, takes the same
  answer without running the formatter.
- **Trees.** Each corpus gives two trees: the snapshot, and the snapshot with
  every index deleted, as the perturbation's stage `unindexed` starts
  (Perturbation). On the first `update` writes almost nothing; on the second it
  writes every index.
- **Stages.** On each tree every side runs `update` (stage `update`, or
  `unindexed`). The formatter then runs over the tree each side left, and every
  side runs on each formatted tree, as in `cross`: `update --check --full`,
  `update --full` and `update --check` (stage `fixed`, or `unindexed fixed`).
  Every stage is compared by the comparison rule and the cache rule. A formatted
  stage starts cold: the formatter's writes leave the counts of each file it
  changed stale, at the moment the side that wrote the tree recorded them, which
  the cache rule would read as a difference between the trees.
- **What update wrote, what the formatter changed.** On a run of a formatted
  tree, the files `update` wrote are the paths below the wiki root and outside
  its cache folder that the first `update` touched or whose manifest it changed,
  on the side whose tree it is; the files the formatter changed are those whose
  bytes it changed there. A write of `update --full` is read the same way.
- **Stamps.** Inside a repository `update` stamps again a tracked page whose
  text differs from the committed one and whose time lies far from its stamp
  (Perturbation, Times), and the formatter's write is such an edit. A write of
  `update --full` to a file the formatter changed, in which the lines that
  differ are `updated` lines of the frontmatter and nothing else, is
  `restamped`: the result lists it apart, and it fails nothing.
- **Headings the formatter made.** The formatter writes an underlined heading,
  and a `#` followed by a tab, as a `#` heading on one line, which `update` then
  reads as the page's heading. CommonMark also reads the line above a line of
  only `=` as an underlined heading, inside a display equation too. `update`
  reads as the page's heading the first line `# Text`, up to three spaces in,
  below the frontmatter and outside fenced code blocks. A write of
  `update --full` to a file the formatter changed, in which the lines that
  differ are `updated` lines of the frontmatter and one line of the body, is
  `retitled` where that line is the first heading `update` reads in the
  formatted file and a heading in the written one, and the first heading
  `update` reads in the file before the formatter ran is absent or stands
  unchanged as a later heading of the formatted file: the formatter made the
  heading and `update` wrote the page's own over it. A heading the formatter
  only respelled is the author's, and a write over it is a finding. The result
  lists a `retitled` write apart, and it fails nothing. `LISTED` in
  `parity/mdformat.py` names the kinds that fail nothing; a kind taken out of it
  is read as `undone` or `overwritten` again.

The findings, each on one run of a formatted tree:

| Finding       | Rule                                                                                                                                                                                                               |
| ------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `undone`      | `update --full` writes a file that `update` wrote and the formatter changed, other than in a write the result lists apart: it undoes the formatter, and the hook and `update` would rewrite the file on every run. |
| `unchecked`   | the formatter changed no file but those `update` wrote, and `update --check --full` does not exit 0: the generated bytes did not survive the formatter as `update` reads them.                                     |
| `unformatted` | `update --full` writes a file the formatter left alone, or deletes one: the formatted tree is no fixed point of `update`.                                                                                          |
| `overwritten` | `update --full` writes a file the formatter changed and `update` did not write, other than in a write the result lists apart: `update` takes back what the formatter made of the author's file.                    |
| `unsettled`   | the last `update --check` does not exit 0: `update --full` left work for another run.                                                                                                                              |

The first two are the survival of what `update` generates; the other three the
fixed point of the formatter's output under `update`. The formatter may change a
file that `update` wrote: it wraps an index row longer than 80 columns, and
`update` reads the wrapped row back as the row it wrote. Such a file is counted
as `reformatted` and fails nothing by itself; the rules hold `update` to reading
it back. A finding on a run of v1 alone is v1's or the formatter plugin's, not a
second engine's: it goes to the lead as an item of its own, reduced to a
synthetic fixture with no corpus text.

- **Sides.** With no `--engine` both sides are v1, under `PYTHONHASHSEED=1` and
  `PYTHONHASHSEED=2`, and a command the registry excuses fails the run. With
  one, the runs are v1, the engine, and the engine with `WIKI_THREADS=1`; the
  engine takes the cases of the ported commands (Partial Engine), and what the
  registry excuses passes. The engine must take both `update` and
  `update --full`: where v1 runs either, v1 writes every tree the rules read,
  and the run would hold none of the engine's writes, so it is refused.
- **Control.** With no `--engine` the run ends with a control, on the example
  wiki with one more page, whose `desc` makes its row in the root index longer
  than 80 columns. v1 runs against a doctored copy of itself
  (`parity/unwrap.py`), whose `update --full` joins each row of the root index
  that the formatter wrapped back onto one line, in place with the index's old
  times put back. The control must report, on both trees, an `undone` finding at
  `_index.md` on each run of the doctored side, and the difference `tree` at
  that index on its `update --full`, and nothing else. A control that reports
  anything else fails the run. The Self-Check table holds it as the check
  `formatter`.
- **Result.** For each run of a formatted tree the result file records how many
  files the formatter took and changed, the files `update` wrote among them
  (`reformatted`), the files it refused with the reason, the `restamped` and
  `retitled` files, and the findings.

## Merge History

A wiki is merged by git, and the engine is part of the merge: git hands each
index that both sides changed to the engine's merge driver, and the tree the
merge leaves is one the engine must then take. The trees real merges leave were
written by every older version of the engine, so no generated tree is as far
from converged, in as many ways. `python -m parity merges` replays every merge
commit of a corpus's history on every side and compares the sides on each. The
replay is `parity/merges.py`.

- **History.** The corpora of one checkout share one history. A run groups the
  corpora it names by checkout and replays each repository once, with the wiki
  roots those corpora declare there. The label of a history is the labels of its
  corpora, sorted and joined by `+`.
- **Snapshot.** Only the repository of the checkout is cloned, its `.git`
  folder: a replay checks out trees of the history, and nothing of the tree the
  checkout stands at today.
- **Merges.** Every merge commit that the snapshot's `HEAD` reaches, oldest
  first. A merge on a branch that `HEAD` does not hold is not replayed.
- **Repository.** A merge is replayed in a repository of the harness's own: a
  new one, with the snapshot's object store as its alternate. It holds nothing
  else of the checkout: no hook, no filter, no local config and no linked
  worktree, each of which a copy of the checkout's own repository would run or
  read. Git packs nothing there by itself. A file the checkout keeps through a
  filter stands in the tree as git stores it.
- **Path.** Each merge runs at a path of its own, `<at>/<commit>`, a slot with
  the three folders of Snapshots. A worker moves its repository there for the
  merge and back when the merge ends. `--at DIR` names the folder, which must
  not exist; the default is `<work>/merges/at`. So the paths a side prints are
  those of every other side, and of every other run that names the same folder,
  however many workers it has. The folder is empty when a run ends, and the run
  removes it.
- **Pass.** One side's pass over one merge has four steps. The first parent is
  checked out, detached, and every file git does not hold there is removed, the
  ignored ones too. The side's merge driver is registered in the repository:
  `merge.wiki.driver` is the side's own command line with
  `_merge %O %A %B %L %P`. Git then merges the other parents under the side's
  environment (`git merge --no-ff --no-edit`): it commits a merge that ends
  clean, at the run's instant and under a fixed identity, and leaves one with
  conflicts in progress, as a merge in a working copy does. Last, each wiki of
  the history that the merged tree declares runs three commands from the neutral
  folder: `update --check --full`, `update --full` and `update --check`. The
  home and the neutral folder are made anew before the merge and before each
  wiki, so no wiki's commands find what another's left there.
- **The merge.** The merge is a stage of one case, `merge`. Git's stdout, its
  stderr, which holds what the driver printed there with every notice line, and
  its exit code are compared as they are. The exit code may be 0 or 1. The tree
  and the touched set are compared as after any command. The index entries the
  merge left unmerged (`git ls-files -u`: mode, blob, stage and path) must be
  the same, and a path where they are not is an `unmerged` difference. Every
  call of the driver leaves the side's identity record, and any other record is
  an `identity` difference; the result records how often git called the driver.
- **The wikis.** Each wiki is a stage named for its root, and its three commands
  are compared by the rules of Comparison and Caches. A merged tree may hold
  anything, so each command may exit 2 as well: `update` refuses a tree that
  holds conflict markers. A wiki that only one side's merged tree declares is a
  `tree` difference at its settings file, before the first command. The
  classifiers are asked about a wiki's commands and never about a merge.
- **Scans.** The whole slot is scanned before the merge, after it and after the
  last command. After a wiki's command only that wiki, the home and the neutral
  folder are scanned, and a path a command changed anywhere else shows at
  `(end)`, as a `tree` difference of the run that changed it. A worker keeps its
  manifest from one pass to the next: a file keeps its digest while its inode,
  size, mode and both times are what the last scan saw. The caches of the other
  wikis are no part of a stage's tree: each side wrote them at its own moment,
  and the stage of their own wiki compares them by the cache rule.
- **What a merge was.** A result records for each merge, as the reference side
  ran it: how often git called the driver, how many index entries stayed
  unmerged, the wikis `update` refused, and the wikis whose second
  `update --check` still found something to do. None of these fails a run: they
  are what v1 makes of that tree, and the other side must make the same of it.
- **Sides.** With no `--engine` both sides are v1, under `PYTHONHASHSEED=1` and
  `PYTHONHASHSEED=2`, and a command the registry excuses fails the run. With
  one, the runs are v1, the engine, and the engine with `WIKI_THREADS=1`, and
  what the registry excuses passes.
- **One thread.** `--one-thread N` runs the engine with `WIKI_THREADS=1` only on
  the merges of the fixed sample of `N` (Sample); without it that side replays
  every merge. A gate names its own sample, so a thread fault that only a merged
  tree shows is looked for on one merge in twenty, and on every tree of every
  other layer. A gate's engine layers also replay that sample whole
  (`--whole-sample N`, Shared Replays).
- **Partial engine.** An engine holds the ported commands alone (Partial
  Engine), and a pass of it is v1's wherever it holds none. The merge's one case
  names the driver's command, `_merge`: until the list holds it, the driver git
  calls in the engine's pass is v1's, registered under v1's command line and run
  under v1's variables, and its identity records are v1's. Of a wiki's three
  commands the engine runs those an entry takes. With `update --check` listed
  and `update` not, v1's driver makes each merge, the engine's two dry runs are
  compared with v1's on the merged tree and on the tree v1's `update` left, and
  that `update` is v1's on every pass. A history's summary line says how many
  cases the engine took of those its merges ran, and a run in which it took none
  of any exits 1.
- **Workers.** `--jobs N` replays that many merges at once, each worker a
  process with one repository. A worker takes up to eight merges at a time,
  neighbors in the history, since the tree of a merge is close to the tree of
  the merge before it; the workers then end together, though the merges of a
  history differ widely in what they cost. Fewer merges than eight for each
  worker are dealt out evenly, so every worker has some.
- **Sample.** `--sample N` replays the fixed sample: the merges whose commit,
  read as a number, is a multiple of `N`. A merge is in the sample of every run
  or of none, however far the history has grown.

### Shared Replays

Most merges of a history are made by git alone, and leave a wiki as another
merge left it. The commands of such a wiki run once: the first merge that hands
a wiki an input replays it, and every later merge that hands a wiki the same
input takes that replay, on each side.

- **Which merges.** A merge shares the replays of its wikis when git made it
  alone: it called no driver, left no index entry unmerged and exited 0, and no
  wiki of the merged tree lies inside another. A merge that reached the driver
  or was left with a conflict runs every command, at its own path. Whether git
  calls the driver on a merge does not hang on which driver is registered, so a
  side that leaves no identity record to count the calls by takes the reference
  side's count.
- **Input.** The input of a wiki is all that `update` reads of a merge, in v1
  and in an engine that follows it, and a digest names it. It covers the wiki's
  path in the tree and every path below it (kind, mode, size, content). In each
  folder above the wiki, up to the top of the tree, it covers the entries a
  command reads there: `.gitignore`, `.gitattributes`, `.gitmodules` and `.git`,
  which git reads for its ignore rules, its attributes, its submodules and the
  bounds of the repository, and `_index.md` and `.wiki` with everything below
  it, where a command looks for an index and a settings marker above its root. A
  path is matched in any case, as a file system that ignores case finds it;
  where the file system tells case apart, the digest reads a few files more. And
  it covers what git holds of the wiki, which is the tree `HEAD` names at its
  path and the index entries below it, since the commands ask git for the paths
  it ignores, the files that differ from `HEAD` and the text `HEAD` holds of
  them, each below the wiki alone.
- **What the input leaves out.** Everything else a command reads is the same for
  every merge of a run: the config of the worker's repository and its
  `info/exclude`, which the commands that make the repository write and the key
  of an input names (History Cache); the home and the neutral folder, which are
  new for each wiki; and the path, the arguments and the variables, which the
  digest gives (Path, below). The rest of the tree, the other files of the
  folders above the wiki, the other wikis and the folders `links.external` names
  among them, the commit `HEAD` names and the history behind it are no part of
  the input: `update` reads none of them. A generated row that names a path
  outside the wiki is tested for a file there and then kept as it is, whatever
  the test finds, unless the path leads back into the wiki through a link
  (Links). File times are no part of the input either, as they are none of a
  cache entry (Times, below).
- **Links.** A wiki shares no replay where a symbolic link could lead a command
  to a path the digest does not hold: where its root is reached through a link,
  where a link, or a path that is neither file nor folder, is among what the
  digest reads, and where a link anywhere else in the tree leads into the wiki.
  Such a wiki runs at its merge's own path.
- **Path.** A wiki that shares a replay runs at `<at>/<digest>`: the worker
  moves its slot there for the three commands and back. So every replay of one
  input is handed the same arguments, working folder and variables, and what a
  side prints there holds no commit. Two workers never stand at one path: a
  worker that finds the path of an input taken waits, and then takes the replay
  the other left. It waits as long as the three commands may run, and then ends
  the merge in an error. A worker that dies may leave its slot at such a path,
  so the run then stops the others and ends in an error at once.
- **What a merge records.** A wiki's stage names its input (`input`, or `null`
  where it shares none) and the runs that took their commands from a replay of
  it (`shared`). Its cases are the replay's, and the stage is compared as on the
  merge that ran it: the tree it started from, then what each command changed. A
  history's summary line says how many wikis took the replay of the same input
  on every side.
- **Whole.** `--whole` replays every command of every merge on every side that
  runs: no wiki's commands are taken from a replay, and a run with no engine
  replays the merges the cache holds too. Where the run already holds a replay
  of a wiki's input, the first one stands beside the new one as a run named for
  the side and `earlier`, and the two are compared as two sides are. Where the
  cache holds the merge, a run with no engine compares what it holds with v1's
  first side as a run named `cache` (History Cache); where it holds only the
  input of a wiki of the merge, it compares that input's entry with the wiki's
  stage the same way, so a stale input is reported and not stored beside a new
  merge. A run named `cache` or `earlier` that differs joins its stage's runs in
  the result, with its streams. So a whole replay shows that a wiki's result
  follows from its input alone: the proof to run over a whole history when the
  input's definition changes, or when an engine comes to read more of git or of
  the tree than the input holds.
- **Whole sample.** `--whole-sample N` replays the merges of the fixed sample of
  `N` (Sample) whole, and the others as a run without `--whole` does. v1 cannot
  change, but an engine changes with each session, so a gate's engine layers
  replay its sample whole: an engine that comes to read outside the input then
  differs from v1 there, on one merge in twenty.

### History Cache

v1 does the same on a merge every time, so what it did is kept. `--cache DIR`
names the folder, and an entry holds what v1 left, as its processes and its
trees left it: for the merge and for each command of each wiki, stdout, stderr
with the notice line, the exit code, whether the identity records were v1's, the
touched set, the changed manifest content and the cache view; then the unmerged
entries, the count of driver calls and a digest of the tree the merge started
from. It holds no verdict and no part of a result file: a run reads the streams
as it reads a live side's, compares the pass anew and makes the merge's row from
it. So a change to the comparison, the registry or the report needs no fill.

- **Two kinds of entry.** The entry of a merge holds the merge itself, and the
  commands of each wiki that ran at the merge's own path. A wiki that shares a
  replay (Shared Replays) is held once, in the entry of its input, and the
  merge's entry names the digest. A merge is held when its entry and the entry
  of every input it names are there.

- **Key.** An entry is keyed on what v1 was handed, and on nothing of the
  harness that v1 is not handed. Of v1: a digest of the engine files of the
  oracle commit, which are the mode, blob and path of every file under `wiki/`
  outside `wiki/skills`, with the file that states the version counted without
  that line; a digest of the reference side's constraints file; the version of
  its interpreter; and its command line, with the oracle checkout and the
  harness's folder named by what they hold and not by where they lie, and a
  digest of the harness's files it names (the launcher), each as the source
  Python writes back from it. Of the host: `git --version`, a digest of git's
  system config, which v1's git commands read, the platform and the file mode
  mask. Of the run: the instant, and the shape of what an entry holds. Of a
  merge: its commit and its parents, the wiki roots of the history, the git
  commands that make the worker's repository and check out the first parent, the
  two that register the driver, the merge's command and variables, and for each
  root the arguments of the three commands, their working folder, their
  variables and the files of their home, all at `<at>/<commit>`. Of an input:
  its digest, the git commands that make the worker's repository and register
  the driver, whose config the wiki's git commands read, and the same four
  things of its wiki at `<at>/<digest>`.

- **Made of what runs.** Each of those values is the one the pass itself runs
  with: the key and the pass call the same definitions for the commands, the
  variables and the home. So a change to the harness that changes what v1 is
  handed moves the key, and a change that does not (a comment, the comparison,
  the report, the dealing of merges to workers) leaves it. A step added to a
  pass beside those definitions is not keyed: it joins them. A change to what an
  entry holds (a field of a manifest's content, of a cache view or of an entry)
  moves the number `_HOLDS` in `parity/merges.py`, which is in every key.

- **Fixed by the run.** What v1 reads that no key names is the same on a host
  for every run: what git's templates write into the worker's repository beside
  the commands above (the `info/exclude` and the other config keys of `init`),
  which `git --version` and the host fix, the zone data of the interpreter, and
  the file system below the folder the merges run in, which the path names. File
  times are the moment's (Times, below).

- **Stale entries.** A full gate replays the fixed sample whole on v1 with the
  cache (`merges --sample N --cache DIR --whole`): each merge of the sample runs
  on both seeded sides, and what the cache holds of it stands beside the first
  as a run named `cache`, compared with nothing registered. A merge of the
  sample the cache does not hold yet is compared the same way with the entry of
  each input it shares with a stored merge. A difference there is an entry that
  is no longer what v1 does, and fails the gate. The entry stays as it is, and
  the merge is not stored.

- **v1 alone.** A run with no `--engine` does not replay a merge the cache
  holds: its row is made from the entry and says `cached`. On a merge it
  replays, a wiki whose input the cache holds takes its commands from there on
  both sides. A merge is stored when the two sides show no difference and no
  excused command: the entry of each input the cache does not hold yet, then the
  entry of the merge. Only this run stores, because it alone holds v1 against
  itself; its first side, v1 under `PYTHONHASHSEED=1`, is the side the key
  names.

- **With an engine.** The reference side's pass comes from the cache where the
  cache holds the merge, and only the engine runs. The cached pass stands on the
  tree the engine's pass started the merge from, and each later stage on what
  the entry's own commands made of it. Where the digest of that first tree is
  not the entry's, the merge shows a `tree` difference at `(baseline)` with no
  path: git checked out another tree than when the entry was made. A merge the
  cache does not hold runs v1 beside the engine, taking from the cache the wikis
  whose inputs it holds, and nothing is stored.

- **New merges.** `--new` replays only the merges the cache does not hold. With
  an engine that is each merge v1 has not run yet, against v1 as it runs there.

- **Fingerprint.** `merges.fingerprint` is a digest of the key of a merge and
  the key of an input that no history holds, at a path and an instant of no run:
  it moves with the stamp and with every value of the harness a key is made of,
  and with nothing else. A run with a cache records it under `cache` in its
  result file. Two checkouts whose fingerprints agree on one host read each
  other's entries. The stamp reads the shell's file mode mask and the git that
  `PATH` finds, so two checkouts are compared under one mask and one `PATH`: a
  change that must not move the keys is checked, in each under the same shell,
  with:

  ```bash
  python -c "from parity import merges, oracle, selfcheck, suite; \
      named = oracle.load(); \
      kept = selfcheck._seeded(oracle.side(named, suite.REFERENCE))[0]; \
      print(merges.fingerprint(merges.stamp(named, suite.REFERENCE, kept)))"
  ```

- **Same folder.** The path a merge or an input ran at is part of its key, so a
  run finds the entries of another only where both replay their merges in the
  same folder. Two runs with the same `--work` do; runs with work folders of
  their own, as the layers of a gate have, name one folder with `--at`.

Limits of the replay:

- **Times.** Git writes the files of a checkout and of a merge at the moment of
  each pass, and v1 reads a page's modification time against its stamp (see
  Perturbation, Times). A page that a merge leaves changed and uncommitted, with
  a stamp that names the minute or, under a date format, the day of the pass,
  can be restamped on one side and left on the other. The sides then differ on
  that merge, and a second run shows whether the time was the cause.
- **The tree a merge left in history.** A replay reads the parents of a merge
  commit, never its tree: the tree is what git and the side's driver make of the
  parents today, not what the people who merged resolved by hand.
- **The driver's line in git's config.** The harness registers the side's
  command line. That the line an engine's own `init` registers finds the engine
  is a test's to hold.

## Interpreters Run

v1 has no single answer where an answer turns on its interpreter: the Unicode
tables behind its name rules, whitespace, `\w` and NFC, and the build of the
YAML loader. The oracle's interpreter defines parity, and v1 supports others,
with other tables. A wiki that moves from one of those to an engine that follows
the oracle is rewritten wherever the two differ. So
`python -m parity interpreters` compares the alt side, v1 under a second
interpreter, with the oracle on real wikis, and a corpus that fails goes to a
person before an engine is built on the oracle's tables.

- **Sides.** The reference is `oracle` and the compared side `alt`. The run
  takes no other, and no `SIDES` file.
- **Matrix.** Both sides run the whole matrix on a snapshot of the corpus, as it
  stands: the run asks what each interpreter makes of the wiki's real names and
  text, and a perturbation would add only generated ones. Every rule of
  Comparison and Caches holds, stderr included. Two builds of v1 have nothing
  registered between them, so a command the registry excuses fails the corpus
  too.
- **Second run.** Where the two sides differ, the stages that show it run once
  more on the same snapshot, on all three sides. `crossed` shares its
  interpreter with `alt` and its packages with `oracle`. Each of its runs is
  compared, by the rules of Comparison and with no registry entry asked, with
  the reference and with the `alt` run it stands for.
- **Cause.** A difference between `alt` and `oracle` gets its cause from what
  `crossed` does at the same stage, case, aspect and detail. The cause is
  `packages` where `crossed` does not differ from `oracle`, `interpreter` where
  it differs from `oracle` and not from `alt`, and `both` where it differs from
  each: a stream that `crossed` prints a third way is laid to both. An excused
  command is given a cause the same way, with every aspect of its command
  counted. A rule that a run breaks by itself (`wrote`, `unexpected`, `notice`,
  `identity`, a tree at `(end)`) is no difference between the sides: it starts
  no second run and has no cause.
- **Crossed alone.** Whatever the second run shows of a `crossed` run that the
  first run does not show of the `alt` run it stands for is listed apart: a
  difference from the oracle, a rule the run broke by itself, or an excused
  command. It is printed below the corpus's differences and recorded as
  `rerun.alone`.
- **Runs that stand for none.** A stage that continues another runs each side on
  the tree each side left. In the second run it therefore holds `crossed` on the
  tree of `alt` and `alt` on the tree of `crossed`, which stand for no run of
  the first. The result file records them, and no cause reads them.
- **Crossing.** A run exits 2 on an oracle file whose `crossed` side names
  another interpreter or other Unicode tables than `alt`, or another constraints
  file or libyaml than `oracle`: such a side tells the two causes apart no more.

### Names

A difference in the tables that no command of the matrix reads today on the
wiki's names is still one a later command may show. So the run also holds the
names against the tables themselves.

- **Tables.** Before the first corpus, the `points` command of each of the two
  sides (`parity/points.py`) prints what its interpreter makes of every code
  point: the properties in the table below. A code point with a property the two
  interpreters do not agree on is a changed one. The result file records how
  many there are, and for how many each property differs.
- **Scan.** The run reads the name of the wiki root of the snapshot, which names
  the wiki where its index names none, and the name of every file and folder
  below it, whatever the wiki excludes: an engine reads a name before it can
  exclude it. It follows no symlink and reads nothing below a `.git` folder. A
  name that holds a changed code point fails the corpus, and the result file
  lists its path with each such code point and the properties that differ for
  it; the path of the root is `.`.

| Read through  | Properties                                                                                                                                                                                                                                                                                                                                                                                                           |
| ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `unicodedata` | `category`, `bidirectional`, `combining`, `east_asian_width`, `mirrored`, `decimal`, `digit`, `numeric`, and the normal forms NFC, NFD, NFKC and NFKD                                                                                                                                                                                                                                                                |
| `str`         | `lower`, `upper`, `title`, `casefold`; `isalpha`, `isalnum`, `isdecimal`, `isdigit`, `isnumeric`, `isspace`, `islower`, `isupper`, `istitle`, `isprintable`; `isidentifier`, as the start and as a later part of an identifier; `splitlines`, as the end of a line; `title`, as a cased letter before another letter; `lower`, as a code point it reads past when it looks for a cased letter before a capital sigma |
| `re`          | the classes `\w`, `\s` and `\d` of a `str` pattern; the lower and the upper case a `str` pattern compares a code point by under `IGNORECASE`, and the other code points it then matches for one in lower case                                                                                                                                                                                                        |

`unicodedata.decomposition` is left out: the normal forms hold the mapping it
prints, and what it answers for a Hangul syllable turns on the interpreter's
version, not on its tables. The two cases of `re` are read through the functions
of the interpreter that `re` calls, since no method of `str` returns what they
answer and no pattern shows it for every code point. The scan reads names, not
text: the matrix runs `lint`, `update` and the cache builds over every page of
the wiki, and a property of a code point in a page's text reaches a file only
through those.

## Registry

`parity/differences.toml` is the registry of differences: the one list of what a
second engine may do differently from v1. A comparison excuses a difference only
when an entry explains it, and every other difference fails the run.

```toml
[D1]
scope = "<what differs, and what must still match>"
reason = "<why the difference is registered and not matched>"
status = "approved"
question = [7]
check = "classifier"
tests = []
```

- **Status.** `proposed` or `approved`. An approved entry cites in `question`
  the numbers of the questions whose Decision lines approve it. A proposed entry
  is excused like an approved one, and holds a release.
- **Check.** `classifier`: harness code recognizes the difference in a
  comparison (Classifiers, below). `test`: the tests that `tests` names pin it,
  and a difference of its kind anywhere else is unregistered. `none`: nothing
  checks it, and `unchecked` says why. An entry with a classifier names tests
  too where a test pins one of its clauses. `tests` is empty until the test
  exists.
- **Refusals.** Every run reads the file first, and exits 2 on an entry that is
  not a table, an entry with a missing field, a field under another name than
  those above, a field of the wrong shape (`question` is a list of numbers and
  `tests` a list of strings; every other field is a string), a status or a check
  outside those above, an approved entry that cites no question, or an unchecked
  entry that gives no reason. The entries with the check `classifier` must be
  exactly the entries the harness has a classifier for.
- **Second engine.** The registry lists what a second engine may do differently
  from v1. Two builds of v1 have nothing registered between them: the alt side
  against the oracle, or one release against the next. A `matrix` run therefore
  fails on a command the registry excuses, and lists it as `registered`, unless
  `--registered` says that side `b` is a second engine, or `--engine` names one.
  The self-check and its doctored checks run one engine and fail the same way.
- **Release.** `python -m parity registry --release` also exits 1 while an entry
  is proposed, or names no test where tests check it. Without `--release` the
  command prints the same lines and they do not fail it.

### Classifiers

A classifier is the part of the harness that recognizes one registered
difference. It exists only for an entry whose difference can appear on input the
harness did not choose: D1, D2 and D3.

- **Reference.** The first run of a stage is the reference, and the classifiers
  take it for v1. Each later run is judged against it.
- **Whole commands.** A classifier reads one command as the two runs ran it: the
  arguments, both streams, both exit codes, what the later run touched, and the
  bytes of `<root>/.wiki/settings.json` as the reference's command found them.
  Every difference between the two runs on that command is excused together, or
  none is. The result lists the command once, under the entry's id, as
  `registered`.
- **Never excused.** A difference before the first command or after the last
  (`(baseline)`, `(end)`), and the rules a run breaks by itself: `wrote`,
  `notice` and `identity`. `unexpected` is excused in one case only: the exit
  codes differ, and the entry that explains the command covers that.
- **Judge.** Whether v1's own library raises on an input, and whether an input
  is outside the supported set, is decided by the reference side's interpreter
  and by nothing else. `parity/judge.py` runs there, under the variables the
  side's commands get, and answers one JSON request per line. A reference side
  with no judge leaves every such question unanswered, and the difference stays
  a difference.

| Entry | Excuses                                                                                                                 | Holds when                                                                                                                                                                                                                                                                                                                                                                                                             |
| ----- | ----------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D1    | `stderr` alone                                                                                                          | The two streams are equal up to the end of one wiki-written prefix, and each then ends with one line of text.                                                                                                                                                                                                                                                                                                          |
| D2    | `stderr` alone, or `stdout` alone; or the exit code with either stream or both, where the parsers read in another order | `stderr`: both sides exit 2 with an empty stdout, and v1's stderr is a usage error, or the help page of a command line that is empty or `--`. `stdout`: the arguments hold `--help`, `-h` or a short cluster with `h`, both sides exit 0, v1's stdout opens with `Usage: ` and the other side's keeps what v1's page says (D2, help). The exit code: one of the three shapes of the parser's order, below.             |
| D3    | every aspect that compares two runs, and the refusal's `unexpected`                                                     | The other side exits 2, touches nothing, prints nothing on stdout and one `Error: ` line on stderr. Either v1 exits 0 or 1 and the judge calls an input of the command unsupported, or v1 exits 2 with its line for an invalid pattern last on stderr and the judge calls that pattern outside the set whatever `re` makes of it. A refusal of a settings field names the field, whatever v1 exits with of 0, 1 and 2. |
| D20   | the exit code with either stream or both, where the parsers read a valued option in another order                       | One of the two shapes of D20, below.                                                                                                                                                                                                                                                                                                                                                                                   |

- **D1, prefixes.** A text may follow four prefixes.
  `Error: Invalid regex <the pattern's repr>: ` on a `match` command, where the
  judge's `re.compile` raises on the pattern and v1's text is what it raises
  with. `Error: naming.pattern in .wiki/settings.json is not a valid regex: `,
  held the same way for the pattern of the settings file.
  `Error: Malformed JSON in .wiki/settings.json: `, where the judge's
  `json.loads` raises on the file's text and v1's text is what it raises with.
  `Error: Invalid FTS5 query <the query's repr>: `, which needs no judge: the
  text behind it is SQLite's.
- **D1, one line.** A text runs from the prefix to the end of its line, and that
  line ends the stream on both sides. A line behind it is not a library's text,
  so the command is reported. That holds for v1's side too: a text that carries
  a line break of the input (`re`'s for a pattern such as `[z-<newline>]`,
  SQLite's for a query that names a column across a line break) is reported and
  not excused.
- **D1, patterns.** The pattern of a `match` command is its first positional
  argument, compiled with the flag `i` under `--ignore-case`. The pattern of the
  settings file is its `naming.pattern`.
- **D2, usage errors.** v1 prints `Usage:`, a `Try '... --help' for help.` line,
  an empty line and `Error: <message>`; a command with no help option (`_merge`)
  has no `Try` line. Two messages of its parser come with no frame, the
  `Error: ` line alone: `Option '<option>' requires an argument.` (or
  `requires <n> arguments.`) and `Option '<option>' does not take a value.` A
  message that opens with `Invalid value: ` was raised by wiki's own code: the
  other side's stderr, without its empty lines and the lines that open with
  `Usage:`, `Try '` or `For more information`, must be `Error: <message>` and
  nothing else. Any other message is the parser's own, and the other side's
  stderr only has to hold something. Where both sides open stderr with the line
  a pinned clock prints (`WIKI_FREEZE_TIME is set: ...`), which a command prints
  before it raises a parameter error, the usage error is read after that line on
  each side.
- **D2, a run with no command.** v1 prints its help page on stderr, as the usage
  error of an empty command line and of a lone `--`, and exits 2. The other
  side's stderr keeps what that page says (D2, help).
- **D2, the parser's order.** v1's parser reads a whole command line before it
  acts on `--help`, `-h` or `--version`, and checks for arguments a command does
  not take after that. A second engine's parser acts on each argument as it
  reaches it. A help option here is `--help`, `-h`, or a short cluster (one `-`
  and letters, `-hx`) that holds `h`: both parsers read a cluster one letter at
  a time. In the three shapes below the two answer differently, and the
  classifier excuses the exit code and both streams there, and nothing else. A
  `--` that is not first ends the arguments the first two shapes read. Every
  other command line keeps v1's answer: an unknown option before a help option,
  a help option before an argument too many, and a `--` before a command that
  runs are reported.
- **D2, a help or the version option first.** v1 exits 2 with a usage error
  whose message names an option it refuses: `No such option: <option>`, or
  `Option '<option>' does not take a value.` A help option, or `--version`
  before any command, stands before the argument that spells that option (alone
  or as `<option>=<value>`, or as a short argument whose first letter v1 names
  when the help option stands in an earlier argument, `-2:` for `-2`), and no
  command stands between the two; or, where v1 refuses one letter `-<c>` of a
  short cluster, an `h` stands before `<c>` in that cluster. The other side
  exits 0 with an empty stderr and prints, for `--version`, one line, and for a
  help option the help page of the command it stands in: a page with a usage
  line at the start of one of its lines, `Usage: <program>` and then the command
  the arguments before the help option name, or, where they name none, no
  command (the root's page).
- **D2, an argument too many first.** v1 exits 0 with an empty stderr and prints
  the help page of the command the first argument names. Between the command and
  its first help option stand only arguments that are no option and flags that
  page lists under `Options:` (a name with no metavar), and the arguments are
  more than the usage line of that page names; a usage line that names `...`
  takes any number. A lone `-` is an argument; any other option might take the
  next argument as its value, so the shape does not hold. The other side exits 2
  with an empty stdout and something on stderr.
- **D2, a `--` first.** The first argument is `--`, and v1 exits 0 with an empty
  stderr: it prints a help page that a help option behind the `--` asks for, or
  the version, one line, where `--version` is the next argument. The other side
  exits 2 with an empty stdout and something on stderr.
- **D20, a valued option.** Two more shapes part the two parsers where an option
  that takes a value takes part, and the classifier excuses the exit code and
  both streams there, and nothing else. A help option, at one level of the
  command line, stands before the last argument, an option that takes a value
  and lacks it: v1 exits 2 with `Option '<option>' requires an argument.`, and
  the other side exits 0 with an empty stderr and prints the help page of the
  command the help option stands in, as in D2's first shape. Or v1 exits 0 with
  an empty stderr and prints the help page of the command the first argument
  names, and between the command and its first help option stand only arguments
  that are no option, flags that page lists under `Options:`, and the other
  options it lists, each with its value in the next argument or after an `=`,
  one such option at least; the arguments are more than the usage line names.
  The other side exits 2 with an empty stdout and something on stderr.
- **D2, help.** The classifier excuses the layout of a help page, and holds the
  other side's page to what v1's says: the paragraphs of its description, the
  name of each option, and the text of each argument and option with its
  `[default: ...]` marker, each found in the other page with whitespace left out
  of both (v1 wraps a hyphenated word at its hyphen). It leaves out the commands
  of the root page, typer's two completion options and the `[required]` marker,
  which the other layout states by its brackets. The same holds for the page a
  run with no command prints as its usage error. That the commands a page lists
  are v1's is a test's to check.
- **D3, inputs.** The settings file's `naming.pattern` and `timestamp.timezone`,
  and the pattern of a `match` command.
- **D3, the refusal's line.** v1 checks both settings fields as each command
  that reads policy starts (`init`, `update`, `new`, `lint`, `map`, `search` and
  `match`), and in no other command, so a tree whose field is outside the set
  would otherwise excuse any one-line error of those commands. A refusal of a
  field must hold the field's name as v1's own settings errors spell it
  (`naming.pattern`, `timestamp.timezone`), and the field must be one the judge
  calls unsupported. The line that refuses the pattern of a `match` command is
  not held to any words: the input is that command's own argument.

The supported set, as the judge decides it:

| Input        | Inside the set                                                                                                                                                                                                                                                                                        | Outside it                                                                                                                                                                                                                                                               |
| ------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| A regex      | Literals and escapes, `.`, character classes, the digit, word and space classes with their negations, `^`, `$`, `\A`, `\Z`, `\b`, `\B`, capturing, non-capturing and named groups, alternation, greedy and lazy quantifiers, lookahead, lookbehind, backreferences, and the flags `i`, `m`, `s`, `x`. | Possessive quantifiers, atomic groups, conditional groups, the flag `a`, a backreference compared without case, a repeat of two rounds or more of what can match the empty text, a named character `\N{...}`, groups nested more than 20 deep, and any other parse node. |
| A named zone | A zone with a file on `zoneinfo.TZPATH`.                                                                                                                                                                                                                                                              | A zone with none, which v1 loads only where the `tzdata` package is installed.                                                                                                                                                                                           |

- **Regex walk.** The judge walks the tree `re._parser.parse` returns. A flag
  counts where it is in force: an inline group that sets `i` puts the
  backreferences inside it outside the set, and one that clears it does the
  reverse. The flag `u` changes nothing in a text pattern and is inside the set.
- **An empty round.** A repeat whose upper count is two or more (`*`, `+`,
  `{2}`, lazy or greedy) of an item whose least width is zero, such as `(a*)*`,
  `(a|)+` or `(x?){2}`, is outside the set: `re` ends the repeat after a round
  that matched nothing and keeps the groups of that round, which no other engine
  does. The judge reads the width as `getwidth` gives it. `(a+)*` and `(a*)?`
  are inside the set.
- **Nesting.** Groups nested more than 20 deep put a pattern outside the set,
  and groups nested more than 100 deep put it outside whatever `re` makes of it:
  a second engine compiles no deeper, and its parser reads no deeper, so up to
  that depth Python's error and warnings past the groups are the pattern's. The
  depth is the parser's, as far as it reads: a group, a lookaround and a branch
  of a conditional are each a level. So where Python's own stack runs out, a few
  hundred levels down, is no part of the verdict.
- **A named character.** The parse tree holds a named character `\N{...}` as the
  literal it names, so the judge wraps `unicodedata.lookup` around a parse of
  its own and calls the pattern outside the set where the parser looked a name
  up: none in a comment, a comment group or behind an escaped backslash, and
  none past an error the parser stops at. Such a pattern is outside the set
  whatever `re` makes of it. A second engine holds no table of names, so it
  cannot tell which error Python gives past a name, nor which warnings: Python
  stops at a name it does not hold and reads on past one it holds. So a name
  `re` rejects is outside the set, and so is a range with a named end
  (`[b-\N{LATIN SMALL LETTER A}]`) and a pattern with any other error past the
  name. The warnings of a pattern a second engine refuses are not compared.
- **A pattern v1 rejects.** Where `re` rejects a pattern, only a named character
  and groups nested more than 100 deep put it outside the set, since the judge
  walks only a pattern that compiles. v1 then exits 2 with its hint lines and
  its line for an invalid pattern (`Error: Invalid regex <repr>: `, or the
  `naming.pattern` line of a settings file), and D3 excuses a refusal of that
  pattern on the other side against them, where its line names `naming.pattern`
  for the settings field. A refusal of a pattern v1 rejects that is inside the
  set is reported.
- **Spellings the walk cannot see.** The judge decides from the parse tree, so a
  spelling the parser folds into a supported node is inside the set: a comment
  group `(?#...)`, which leaves no node; and `\z`, which Python 3.14 reads as
  `\Z` and Python 3.13 refuses as a bad escape. A second engine that refuses one
  of them is reported.
- **Outside the classifiers.** Five clauses of the three entries have no
  classifier code, so a difference of their kind is reported. Two are a test's
  to hold: the text of a failed plugin download (D1), and typer's two completion
  options, which a second engine does not have (D2) and the argv table holds
  (Argv Table, below). The label of a `_merge` error line (D1) is never excused:
  the merge replay runs the driver, and no classifier is asked about a merge. A
  pattern past the compiled-size limits (D3) is a limit of the second engine's
  regex library, which the judge does not hold; the Rust test
  `the_compiled_size_limit_holds_on_both_sides` pins it. A search that exhausts
  the backtracking space of the second engine's regex library where v1 answers
  (D3) is a limit of that library too, which the judge does not hold; the Rust
  test `the_backtracking_engine_runs_out_at_its_stack` pins it, and the function
  differential reports it as a difference.
- **No entry.** One library text has no clause in any entry. `init --settings`
  with text that is not JSON ends in a parameter error of wiki's own code,
  `Invalid value: --settings must be valid JSON (<text>).`, whose `<text>` is
  what Python's `json` raises with. D2 holds a message that opens with
  `Invalid value: ` byte for byte, and D1 covers JSON text only behind the
  malformed-settings prefix, so another text there is reported.

## Self-Check

A result of the harness counts only after the self-check passes on the same
corpus. It runs one engine on both sides.

- **Clean.** The whole matrix, with `PYTHONHASHSEED=1` on one side and
  `PYTHONHASHSEED=2` on the other, must show no difference.
- **Doctored.** A doctored side is a wrapper that runs the real side and changes
  one thing in one command: the last command of one stage, so the change cannot
  reach another command's output. Each check runs that one stage on the doctored
  side alone and compares it with the clean check's run of the stage on the
  first side, the same engine on the same snapshot, which the clean check has
  just shown answers alike under two hash seeds. It must report exactly the
  differences in the table, on that command, and no other. A reused run is the
  first side's own, never one of the doctored side's, so no check compares a
  side with itself by mistake.
- **Nothing registered.** One engine has nothing registered against itself. A
  clean or doctored check fails when a classifier excuses any command, whatever
  it reports.
- **Where it runs.** `selfcheck` runs both on one side. With a second engine,
  `matrix`, `fixtures` and `perturb` hold the clean check in the same run: v1
  under `PYTHONHASHSEED=1` is the side the engine is compared against, and v1
  under `PYTHONHASHSEED=2` runs every case beside them, so v1 runs once on each
  input for both proofs. What the clean check finds is reported apart from the
  engine's differences and fails the run as a fault of the harness (exit 2), not
  as a difference. `matrix --doctored` and `fixtures --doctored` add the
  doctored checks, on the runs of v1 under the first seed; a family that runs
  its own stages alone takes none (Fixture Families). Which corpora a gate runs
  them on is in Gates.

| Check        | The doctored side                                                      | Stage   | Must show as                                |
| ------------ | ---------------------------------------------------------------------- | ------- | ------------------------------------------- |
| `stdout`     | changes one byte of stdout                                             | `full`  | `stdout`                                    |
| `stderr`     | adds one byte to stderr                                                | `full`  | `stderr`                                    |
| `exit`       | changes the exit code                                                  | `full`  | `exit`, `unexpected`                        |
| `file`       | changes one byte of `.wiki/settings.json` in place, old times put back | `full`  | `tree`                                      |
| `mode`       | changes the mode of `.wiki/settings.json`                              | `full`  | `tree`                                      |
| `extra`      | writes one extra file                                                  | `full`  | `tree`, `touched`                           |
| `rewrite`    | writes `.wiki/settings.json` again with the same bytes                 | `full`  | `touched`                                   |
| `stray`      | writes one extra file during a read-only command                       | `write` | `tree`, `touched`, `wrote`                  |
| `counts`     | adds one to a word count in place, old times put back                  | `write` | `cache` (`word_counts.json`)                |
| `index`      | adds a row to each table of `search.db`, old times put back            | `write` | `cache` (`search.db`: `files`, `notes_fts`) |
| `cache-mode` | changes the mode of `word_counts.json`                                 | `write` | `cache` (file list)                         |
| `schema`     | adds a table to `search.db`, old times put back                        | `write` | `cache` (`search.db`: `schema`)             |
| `notice`     | drops the first line of stderr                                         | `full`  | `notice`                                    |
| `identity`   | changes the build id in the identity record                            | `full`  | `identity`                                  |
| `foreign`    | keeps its caches under other names, and writes v1's `word_counts.json` | `query` | `cache` (a file of another side)            |
| `formatter`  | joins each row the formatter wrapped, in place, old times put back     | `fixed` | `undone`, `tree`                            |

The first six are one stdout byte, one stderr byte, one exit code, one file
byte, one mode and one extra written file. The others prove the rules those six
do not reach: the touched set by itself, the read-only rule, four parts of the
cache rule (a cache file's mode, one counts entry, an index row that one side
lacks and the index schema), the notice, the identity and a cache file of
another side. The `exit` check also proves the rule of allowed exit codes. The
doctored side of `foreign` is a second engine that declares cache names of its
own and holds the command of the stage's last case, a `read`, alone: v1 runs
every other case of `query` on its clone, lent the clone's caches, and must show
no difference there; in its own last case the side writes a cache file of v1's,
which is the one difference. The `notice` check is left out for a side that
prints no notice, and the `identity` check for a side that has no identity. The
other parts of the cache rule (the bytes of `.gitignore`, the form and the bytes
of `word_counts.json`, a recorded mtime that is not current, a recorded size,
the text of an index row, and `meta`), a side read in files of its own, the
caches a side starts with, the caches lent to a command, each half of the
touched rule, a deleted path, a symlink's target, an unreadable file, the
`(baseline)` and `(end)` cases, the runs after the second, and an identity
record left twice or not at all have no doctored check; the unit tests in
`parity/tests` pin them.

A stage's comparison turns on the tree it starts from, not on its commands or
the folder they run from. `scoped` starts from the snapshot as `full` does, so
it takes no doctored check of its own: the checks of `full` reach every
comparison it makes.

The `formatter` check is no part of `selfcheck`: `mdformat` runs it as its
control, on the example wiki, and its side doctors `update --full` in each of
the two formatted stages (Formatter Fixed Point, Control). It proves the rule
`undone`; a unit test in `parity/tests/test_mdformat.py` pins each of the other
findings of that section.

### Registry Check

`python -m parity registry` proves the classifiers the way the doctored checks
prove the comparison rules. It runs one engine against a stand-in: a wrapper
(`parity/standin.py`) that runs the same engine and rewrites the streams and the
exit code of the commands it is told to, so it prints what a second engine may
print. A result against a second engine counts only after this check passes with
the same harness and the same oracle. The fixtures bring their own inputs and
arguments, so one corpus proves them.

- **Fixtures.** Each classifier has fixtures it must excuse, and at least one
  negative fixture: a difference just outside the entry's scope, which the
  harness must report as unregistered, with exactly the differences in the
  table. A fixture is one command.
- **Trees.** Each tree is one stage: a clone of the snapshot whose settings file
  holds what the snapshot's holds, with the one member the tree sets. Every
  other setting of the wiki stays, so each tree changes one input of one
  classifier. `snapshot` keeps the file as it is, and `malformed` holds its text
  without the last character.
- **Zones.** Both sides run with `PYTHONTZPATH` set to an empty folder and with
  a `tzdata` package on `PYTHONPATH` that holds the one zone `Parity/Zone`. v1
  then loads a zone that has no zone file, which is the case D3 registers. Each
  folder of the package holds an `__init__.py`, so the interpreter imports it
  ahead of the `tzdata` the oracle side's venv holds.
- **Stand-in.** An edit whose expression matches nothing fails the stand-in: a
  stand-in that prints the real side's words would prove nothing.

| Fixture                                             | Entry | Tree        | Command                                                  | The stand-in                             | Must show as                             |
| --------------------------------------------------- | ----- | ----------- | -------------------------------------------------------- | ---------------------------------------- | ---------------------------------------- |
| `pattern text`                                      | D1    | `snapshot`  | `match (`                                                | prints another text after the pattern    | registered                               |
| `query text`                                        | D1    | `snapshot`  | `search '"' --raw`                                       | prints another text after the query      | registered                               |
| `settings text`                                     | D1    | `malformed` | `lint`                                                   | prints another text after the prefix     | registered                               |
| `changed prefix`                                    | D1    | `malformed` | `update --check`                                         | changes the wiki-written prefix          | `stderr`                                 |
| `naming text`                                       | D1    | `pattern`   | `lint`                                                   | prints another text after the prefix     | registered                               |
| `parser message`                                    | D2    | `snapshot`  | `lint` with an unknown option                            | prints the usage error in another layout | registered                               |
| `parameter message`                                 | D2    | `snapshot`  | `search --limit 0`                                       | keeps the message line in another layout | registered                               |
| `changed parameter message`                         | D2    | `snapshot`  | `map --depth -1`                                         | changes the message line                 | `stderr`                                 |
| `help page`                                         | D2    | `snapshot`  | `lint --help`                                            | prints the page in another layout        | registered                               |
| `help page without a sentence`                      | D2    | `snapshot`  | `lint -h`                                                | leaves out the text of an option         | `stdout`                                 |
| `help before an unknown option`                     | D2    | `snapshot`  | `--help --parity`, from the root                         | prints a help page                       | registered                               |
| `version before an unknown option`                  | D2    | `snapshot`  | `--version --parity`, from the root                      | prints a version                         | registered                               |
| `command help before an unknown option`             | D2    | `snapshot`  | `install --help --parity`, from the root                 | prints a help page                       | registered                               |
| `help before a flag given a value`                  | D2    | `snapshot`  | `install --help --project=x`, from the root              | prints a help page                       | registered                               |
| `short help before a flag given a value`            | D2    | `snapshot`  | `install -h --link=1`, from the root                     | prints a help page                       | registered                               |
| `unknown option before help`                        | D2    | `snapshot`  | `install --parity --help`, from the root                 | prints a help page                       | `stdout`, `stderr`, `exit`, `unexpected` |
| `extra argument before help`                        | D2    | `snapshot`  | `install extra --help`, from the root                    | refuses the argument                     | registered                               |
| `help before an extra argument`                     | D2    | `snapshot`  | `install --help extra`, from the root                    | refuses the argument                     | `stdout`, `stderr`, `exit`, `unexpected` |
| `help before the letter a cluster refuses`          | D2    | `snapshot`  | `install -hp`, from the root                             | prints a help page                       | registered                               |
| `flag before an extra argument`                     | D2    | `snapshot`  | `install --project extra --help`, from the root          | refuses the argument                     | registered                               |
| `lone dash before help`                             | D2    | `snapshot`  | `install - --help`, from the root                        | refuses the argument                     | registered                               |
| `separator before command help`                     | D2    | `snapshot`  | `-- install --help`, from the root                       | refuses the command                      | registered                               |
| `separator before the version`                      | D2    | `snapshot`  | `-- --version`, from the root                            | refuses the option                       | registered                               |
| `separator before a command`                        | D2    | `snapshot`  | `-- lint`, from the root                                 | refuses the command                      | `stdout`, `stderr`, `exit`, `unexpected` |
| `help before an option that lacks its value`        | D20   | `snapshot`  | `read --help --lines`, from the root                     | prints a help page                       | registered                               |
| `extra argument beside a valued option before help` | D20   | `snapshot`  | `read page extra --path elsewhere --help`, from the root | refuses the argument                     | registered                               |
| `option that lacks its value before help`           | D20   | `snapshot`  | `read --lines --help`, from the root                     | prints a help page                       | `stdout`, `stderr`, `exit`, `unexpected` |
| `regex construct`                                   | D3    | `snapshot`  | `match` with a possessive `*+`                           | refuses                                  | registered                               |
| `supported construct`                               | D3    | `snapshot`  | `match` with a greedy `+`                                | refuses                                  | `stderr`, `exit`, `unexpected`           |
| `regex nesting`                                     | D3    | `snapshot`  | `match` with groups 21 deep                              | refuses                                  | registered                               |
| `supported nesting`                                 | D3    | `snapshot`  | `match` with groups 20 deep                              | refuses                                  | `stderr`, `exit`, `unexpected`           |
| `named character`                                   | D3    | `snapshot`  | `match` with `\N{...}`                                   | refuses                                  | registered                               |
| `commented name`                                    | D3    | `snapshot`  | `match` with `(?#\N{...})`                               | refuses                                  | `stderr`, `exit`, `unexpected`           |
| `rejected name`                                     | D3    | `snapshot`  | `match '[\N{EM DASH}--]'`                                | refuses                                  | registered                               |
| `rejected pattern`                                  | D3    | `snapshot`  | `match '[a--]('`                                         | refuses                                  | `stderr`                                 |
| `named zone`                                        | D3    | `zone`      | `lint`                                                   | refuses in a line that names the field   | registered                               |
| `unnamed field`                                     | D3    | `zone`      | `map`                                                    | refuses in a line that names no field    | `stdout`, `stderr`, `exit`, `unexpected` |

| Tree        | Sets in the settings file                  |
| ----------- | ------------------------------------------ |
| `snapshot`  | nothing                                    |
| `malformed` | nothing: the text ends one character early |
| `pattern`   | a `naming.pattern` that does not compile   |
| `zone`      | the `timestamp.timezone` `Parity/Zone`     |

A refusal of the stand-in is an empty stdout, one `Error: ` line behind the
notice, and exit code 2; a refusal of the stand-in's parser is an empty stdout,
a usage error in the second engine's layout behind any notice, and exit code 2.
A fixture run from the root names no `--path`, so its command line is exactly
the shape it stands for: v1's parser would refuse a `--path` the root and
`install` do not take before it reached the shape. The command it refuses is one
that writes nothing on v1, so the stand-in leaves the tree as a refusal does.

## CLI Suite

v1's CLI tests drive the console script as a subprocess and assert on what it
prints, returns and writes. The CLI suite runs them against a second engine with
their own assertions as the verdict, and adds a short table of commands on a
terminal. It runs v1's tests where v1 runs them: from the oracle checkout, under
the `oracle` side's interpreter, with v1's own pytest settings. The checkout is
not edited. One thing changes: every call of `wiki` goes through the dispatcher.

### Dispatcher

The dispatcher is one executable named `wiki`, in a folder that holds nothing
else. It sends each call to a side and becomes that side's command, so the
caller's streams, signals and exit code are the side's own.

- **Routing.** A call belongs to its first argument: the name of a command, or a
  root option such as `--version`. A call that an entry of the ported commands
  takes (Ported Commands, Entries) goes to the second engine. Every other call
  goes to v1, a call with no argument included. With no second engine every call
  goes to v1. The rule is one function, `takes` of `parity/ported.py`, which the
  replay's selection, the matrix and the merge replay call too (Partial Engine);
  the executable states the same rule in shell, and a test holds the two to one
  table of calls.
- **Sides.** A call runs under the caller's environment with the side's own
  variables set over it. A side with no identity gets no `WIKI_TRACE`.
- **Notes.** Before it hands a call on, the dispatcher appends one line of JSON
  to the file `WIKI_TRACE` names: the side the call goes to, and the ported
  command if it is one. A call made with no `WIKI_TRACE` is noted in a file of
  the run's own.
- **Identity.** A trace file holds the notes of its calls and the identity
  records the sides left. The records must be exactly those the notes ask for:
  one record of the side's own for each call to a side that has an identity. A
  record too few is a call that did not run its side. A record too many is an
  engine that ran without passing the dispatcher.
- **Environment.** Whatever calls the dispatcher runs under the built
  environment of the v1 side (Sides), without `WIKI_FREEZE_TIME`: the tests
  bring their own clock, the terminal table reads none, and no notice opens a
  command's stderr.

### Ported Commands

`parity/ported.toml` lists the ported commands: the calls a second engine takes.
Each porting change adds its commands to the list. The file also lists the
crates the engine answers for in full: every function and pattern of the format
map on a path of the crate, and every test routed to the probe on it. The
function differential reads them (Function Differential, Listing). A listed
crate's commands may still be ported in part, as the command list says.

```toml
commands = ["read", "--version", "update --check"]
crates = ["wiki_yaml", "wiki_pytext", "wiki_format"]
```

- **Entries.** An entry is a command, which takes every call whose first
  argument it is, or a command ported in part: the command, one space, and the
  one flag a call of it must hold. `update --check` takes a call of `update`
  that holds `--check` among the arguments behind the command and before an
  argument `--`, behind which a parser reads every argument as a value. A call
  of `update` without the flag goes to v1. The rule reads the arguments as text:
  it does not know which options take a value, so a call that spells the flag
  where its parser reads the value of another option goes to the second engine
  too, and no run of the harness makes such a call.
- **Counts.** A count of the CLI suite and a note of the dispatcher name the
  entry as the file spells it, flag included.
- **Refusals.** A list is refused when it holds a key other than `commands` and
  `crates`, a value that is not a list of strings, an empty string, or one
  command or crate twice. An entry of `commands` is refused when it is not a
  command or a command and one flag: more than one space or more than two parts,
  a second part that is no long option (`--` and lowercase letters, digits and
  dashes), or a flag behind a root option. Two entries that name one command are
  refused, with or without a flag: a call would belong to both. A crate is named
  as a Rust path names it, and a crate the workspace does not hold as a member
  of its own, under `crates/`, is refused.
- **Nothing ported.** With an empty list no call would reach a second engine, so
  a run that names one is refused.

### Tests

- **Where.** The tests are the folder `tests/test_cli` of the oracle checkout.
  The run leaves out what v1's pytest settings leave out, and the result file
  lists those tests.
- **Plugin.** v1's tests take the console script from one helper module, which
  names its path and its folder. A pytest plugin (`parity/plugins`) sets both to
  the dispatcher. A test then reaches the dispatcher three ways: by the helper
  the CLI tests run the script through, which takes the path from the helper
  module; by the path; and by the bare name `wiki` on the `PATH` the helper
  module builds, as git does for the merge driver. A helper module that is not
  imported, or does not hold both names, ends the run with an error.
- **When.** The plugin sets the names as the helper is imported, between the
  helper's own code and the first module that takes a name from it. v1's test
  packages import their test modules, so the first import of any of them imports
  them all, the helper among them, before pytest has loaded any `conftest`; an
  import finder is the one place early enough. Whatever a test module takes from
  the helper is then the dispatcher: a name it binds, a command it builds while
  it is imported, a parameter of a test. A call a module makes while it is
  imported belongs to no test, so it is an `untraced` finding.
- **Version.** One test holds what `--version` prints to the version of the
  package it imports, which its module names `WIKI_VERSION`. A second engine has
  a version of its own. The plugin sets that name, in every test module that
  holds it, to the version the side that takes `--version` states in its
  identity. The test then holds the engine's output to the version its checkout
  states. A side with no identity states no version, and the name stays as it
  is.
- **Past the helper.** A test that finds the console script without the helper,
  for example beside the interpreter, runs v1 unseen: v1's console script leaves
  no identity record. No test of the oracle does. The two tests that run
  `python -c` test v1's Python code and count as tests with no call.
- **Trace.** The plugin sets `WIKI_TRACE` to a fresh file before a test's first
  fixture runs, and the file stays until the next test gets its own. A fixture
  that several tests share is built inside the first test that asks for it, so
  its calls count for that test.
- **Interrupts.** A caller that ignores interrupts, as a shell does for a
  detached job, hands that on to every process below it. The run takes the
  interrupt back before pytest starts, so a test that interrupts a command still
  does.
- **Where trees go.** pytest's base folder for temporary files lies in the work
  folder, and pytest writes no cache into the checkout. A work folder inside a
  repository is refused: `init` registers the merge driver in the repository it
  finds, and that must be one a test made. A work folder below a folder that
  holds `.wiki/settings.json` is refused as in Snapshots.

A run passes when it has no finding:

| Finding                                            | Means                                                                                     |
| -------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| `failed`, `error`, `skipped`, `xfailed`, `xpassed` | A test did not pass, and is not excused. A skip and an expected failure are findings too. |
| `error` or `skipped`, with a test file's name      | The file failed while it was imported, or skipped itself there.                           |
| `identity`                                         | A test's trace file breaks the identity rule of Dispatcher.                               |
| `untraced`                                         | Calls reached the dispatcher with no `WIKI_TRACE`.                                        |
| `unused`                                           | No test called a side of the run, or a ported command.                                    |

- **Skips.** A test that is skipped, or that fails as its mark expects, asserted
  nothing about the engine, so it is no pass.
- **Dropped tests.** A test that the routing table drops under a registry entry
  (Replay, Routing), that called the second engine and that does not pass is
  excused: the entry holds it. The run prints each with the entry, and the
  result file lists them under `excused`. The suite sees how many calls a test
  made, not what each was, so the replay holds the rest: it compares every call
  of such a test that the entry is not about. A dropped test whose row cites
  anything else, one that called v1 alone, and every test of a run with no
  second engine are held as any other.
- **Files.** A test file that is not loaded has no test that runs, so no test's
  outcome tells of it. Where several processes run the tests, pytest goes on
  past a file that fails while it is imported. The file is a finding by itself.
- **Unused.** A run in which a side or a ported command took no call proved
  nothing about it. A run of some tests only is held to the same rule.
- **No call.** `tests/test_cli` also holds tests that call no `wiki`: they test
  v1's Python code in the interpreter. They run and must pass, and the result
  file shows them with no call.
- **Counts.** The run prints, and the result file records, how many tests and
  calls each side took, and the same for each ported command. The number of
  calls turns on how many processes run the tests, because each process builds a
  shared fixture again.
- **Not run.** A run in which pytest collects nothing, or ends on an error of
  its own, is an error of the harness, never a pass. So is a run that pytest
  ends as failed while no test and no file is a `failed` or `error` finding.

### Terminal Table

An engine prints other bytes to a terminal than to a pipe, and only a terminal
turns a typed Ctrl-C into an interrupt. Each case of the table is one command
with a pseudo-terminal as its three streams. It runs twice on one wiki at one
path: on the v1 side, and through the dispatcher, which sends it to the side
that has its command. With no second engine both runs are v1, and the table
checks itself.

| Case        | Command                               | Typed  | Allowed exit code |
| ----------- | ------------------------------------- | ------ | ----------------- |
| `sequences` | `read` of a page with terminal bytes  | none   | 0                 |
| `error`     | `read` of a page the wiki lacks       | none   | 2                 |
| `interrupt` | `read` of a page of several megabytes | Ctrl-C | 130               |

- **Wiki.** The v1 side makes the wiki with `init`, and the harness writes the
  pages. The first page holds a color sequence, a title sequence, a bell, a unit
  separator and a delete. The long page's body is one line of dots. The table's
  commands write nothing, so both runs read the same tree.
- **Terminal.** The pseudo-terminal is the command's controlling terminal, 24
  rows by 80 columns, and `TERM` is `xterm-256color`. It passes output on as
  written, echoes nothing that is typed and drops no output on an interrupt. So
  the harness reads every byte the command wrote, on either stream, in order.
- **Keys.** Ctrl-C is typed once the command has shown its first bytes. The long
  page is larger than any terminal buffer in use, so the command is still
  printing it then. A command that has ended by then takes no key, and its
  output is compared as it is.
- **Compared.** The bytes shown and the exit code, where a command ended by a
  signal has the negated signal number. In the `interrupt` case the length of
  the page's head that a side shows turns on timing, so each output is compared
  from where it leaves the page's text. A side that opens its own text with the
  page's next byte would hide that byte. Inside the long line the next byte is a
  dot, which no interrupt text starts with. A line end, which one may start
  with, follows only the page's first lines and its last dot.
- **Each run by itself.** A run that ends with a code its case does not allow is
  an `unexpected` difference, as in the matrix. A run that does not leave its
  identity record is an `identity` difference; for the dispatcher's run that is
  the identity rule of Dispatcher, for exactly one call.

| Aspect       | Meaning                                         | Detail        |
| ------------ | ----------------------------------------------- | ------------- |
| `output`     | the bytes the two runs showed differ            | empty         |
| `exit`       | the exit codes differ                           | empty         |
| `unexpected` | a run ended with an exit code its case forbids  | the exit code |
| `identity`   | a run did not leave the identity record it owes | empty         |

A difference names the table as `terminal`, the run (`dispatcher`, or the v1
side's name) and the case.

## Argv Table

Two argument parsers can read one command line two ways and still both answer
something plausible. `parity/argv.toml` is the argv table: command lines that
put the parser to work, which `python -m parity argv` runs on every side. It
holds the root's options and, for each ported command, the shapes in which a
parser shows how it reads a command line: each paired flag, a negative number,
an empty value, a value that starts with a dash, an option given twice. A change
that ports a command adds its rows. The CLI suite routes a call by its first
argument, so it cannot send a command line that opens with an option, or with a
command no entry ports, to a second engine; the table sends every row there.

```toml
[[case]]
args = ["install", "--help", "--bogus"]
exit = 2

[[case]]
args = ["--install-completion"]
entry = "D2"
```

- **Rows.** `args` holds the arguments exactly as the command line holds them,
  with no `--path`: every command runs from the wiki's root. `exit` is the exit
  code v1 ends with. A row that pins a clause of a registry entry that no
  classifier holds names the entry in `entry` in place of `exit`, since v1's
  answer there may turn on the host: typer finds the shell it installs
  completion for from the processes above the command.
- **Refusals.** A table is refused when it holds a key other than `case`, a row
  that is no table, a field other than those above, arguments that are no list
  of strings or hold a null character, an exit code that is no whole number from
  0 to 255, a row with neither or both of `exit` and `entry`, an entry the
  registry does not hold, or one command line twice.
- **Wiki.** The v1 side makes one wiki with `init`, once, with an empty home
  beside it. Each command of each side runs on a fresh copy of the two at one
  path, from the wiki's root, under the fixed clock, so no command finds what
  another left.
- **Sides.** With no second engine the table runs every case on v1 twice, under
  `PYTHONHASHSEED=1` and `PYTHONHASHSEED=2`. With one it runs every case on v1,
  on the engine, and on the engine with `WIKI_THREADS=1`.
- **Compared.** Each later side against v1: both streams, the exit code, and the
  manifest content of the wiki and the home after the command, with the cache
  folder left out, since each side keeps caches of its own; on stderr a side's
  own cache names read as v1's below the wiki's cache folder (Caches, Printed
  names). Each side by itself: the exit code the row states (`unexpected`), the
  clock's notice exactly where v1 printed it (`notice`), and its identity record
  (`identity`).
- **Versions.** A stdout that is a side's own version line, and nothing else, is
  compared as any version: a second engine states a version of its own. The
  version is the one the side's identity states, or, for a declared side that
  states none, what its `--version` printed; a version line that holds more than
  the version is a `stdout` difference.
- **Registry.** Against a second engine the classifiers judge each later side's
  command whole, as in a stage of the matrix, with v1's judge, and an excused
  command is listed. Between two builds of v1 no classifier runs: every
  difference stays one.
- **A row with an entry.** Against an engine that is no build of v1 the row
  holds the engine to the entry's refusal, not to v1: exit code 2, nothing on
  stdout, something on stderr, and the tree as it was. A side that answers
  otherwise is a `refusal` difference, which names the entry. Between two builds
  of v1, an `--engine` that names a v1 side among them, the row is compared as
  any other.
- **Control.** A run with no second engine ends with a control: the table runs
  again against v1 behind a wrapper that runs the first case that states an exit
  code as the first case that ends with another. The table must report that
  case, with the exit code it does not allow, and no other case; a control that
  is not reported fails the run.

| Aspect       | Meaning                                                                  |
| ------------ | ------------------------------------------------------------------------ |
| `stdout`     | the stdout streams differ, a side's own version read as any version      |
| `stderr`     | the stderr streams differ                                                |
| `exit`       | the exit codes differ                                                    |
| `tree`       | the manifest content of a path differs after the command; the path       |
| `unexpected` | a side ended with another exit code than the row states                  |
| `notice`     | a side printed the clock's notice where v1 did not, or none where v1 did |
| `identity`   | a side did not leave the identity record it owes                         |
| `refusal`    | a second engine did not refuse a row that names an entry; the entry      |

A difference names the table as `argv`, the side, and the case as the command
line, `wiki` and its arguments as a shell spells them.

## Replay

v1's core tests call the engine in process, and assert on what a call returns,
raises, writes and reports. The replay takes those tests as a source of inputs.
It runs them unchanged under v1 with a recorder, and then runs every call they
made again as a command line, on the tree the call found, on each side. Two
sides that agree on every byte there agree on everything the tests assert, if
the command line does what the test's call did. So the replay has two verdicts
for each call: the sides are compared by the rules of Comparison and Caches, and
v1's side is held to the call (Fidelity, below).

- **Where.** The tests are the folders `tests/test_core` and `tests/test_cli` of
  the oracle checkout, run as the CLI suite runs its tests, with every call of
  `wiki` sent to v1: a record is what v1 did in the test.
- **Sides.** With no second engine the replay runs every call on v1 twice, under
  `PYTHONHASHSEED=1` and `PYTHONHASHSEED=2`, and checks itself (Controls). With
  one it runs the calls of the ported commands (CLI Suite, Ported Commands) on
  v1, on the engine, and on the engine with `WIKI_THREADS=1`.
- **Nothing registered.** Between two builds of v1 a call that a classifier
  excuses is a `registered` finding. Against a second engine it is listed.
- **Versions.** A stdout that is a side's own version line, and nothing else, is
  compared as any version, as in the argv table (Argv Table, Versions), so a
  second engine's `--version` agrees with v1's.
- **Modes.** The recorder writes a call in the output mode of its command that
  prints the most (Recorder, below), and each pull request replays that mode
  alone. The other modes are what a user sees, so `--every-mode`, which the
  nightly job passes, also replays each call of an engine method in every other
  output mode of its command, with that mode's option in place of the recorded
  one: `update` in its default and with `--count`, `lint` in its default and
  with `--full` and `--count`, `search` in its default, `match` in its default
  and with `--lineno`, and `map` with `--stat`. `read` and `new` have one mode,
  and a command of the helper is replayed as its test ran it. In another mode
  the sides are compared as in the call's own, and v1 is held to the exit code
  it ends the call's own mode with, since a mode changes how a command prints
  and not what it does: a call that ends with another one is `unfaithful`.
  Fidelity holds the call's own mode alone. The result file lists the calls of
  the other modes under `modes`, each with its mode.

### Recorder

The recorder is a pytest plugin (`parity/plugins`). It stands in for seven
methods of the engine class (`update`, `lint`, `read`, `search`, `match`, `map`
and `new`) and for the module the CLI tests' helper starts commands with.

- **Outermost calls.** A call of a recorded method is one record. What that
  method calls in turn is part of it, and so is a call another thread makes
  while it runs.
- **Command line.** A call is written as the arguments of its command in the
  output mode that prints the most: `update --full`, `lint --json`,
  `match --lines`, `search --json`. A value of the test goes into an option as
  `--option=value`, and the positionals follow `--`, so a value that starts with
  a dash is still a value. The wiki is named with `--path`. A command of the
  helper is recorded with its own arguments.
- **Clock.** Each call runs under a fixed clock, and the record holds its
  instant as `WIKI_FREEZE_TIME`. The recorder sets the variable for a call whose
  test left it unset. A test that puts its own clock method on the engine keeps
  it: the recorder listens to the stamps it returns, and the instant is the one
  that renders as that stamp under the wiki's zone and format. For a command of
  the helper the recorder takes the notice line of its own clock out of the
  stderr the test reads, and the record keeps the stream as the command wrote
  it. A command whose test set the variable runs as the test started it, notice
  and all.
- **Clock of a run.** A run may name one instant for the whole recording
  (`clock` in the recorder's plan). Every call whose test fixed no clock then
  runs at that instant. So does a read of the engine's clock outside a recorded
  call, as by a method the recorder does not record: what such a method stamps
  reaches the calls that follow. Two such runs record the same stamps. The
  replay names no instant, and each of its calls runs at the moment it starts;
  the function differential names one.
- **Blank clock.** An engine reads a blank `WIKI_FREEZE_TIME` as unset. For a
  call in process the recorder does the same, and sets the variable. A helper
  command under a blank value is a test of that reading: it runs with the clock
  running and prints no notice, and it is unformed, because a replay would write
  the stamps of its own moment.
- **Trees.** The trees of a call are top entries of the temporary folder of its
  pytest process: every entry the test has made or written by then, and every
  entry the call names in its arguments, its working directory, its wiki root or
  a variable of its environment. Each process runs under a home of its own in
  that folder, so the home is one of them. The recorder copies the trees before
  the call and after it, with library calls: a test may leave no `cp` on `PATH`.
  A copy keeps modes and modification times. A folder or a file its owner cannot
  read is opened for the copy and closed again; the record lists its true mode.
- **Environment.** The record holds the whole environment of the call and its
  working directory.
- **Kinds.** For each test the recorder counts the notice kinds the engine
  emitted in process and the issue kinds `lint` returned. Each record of an
  engine call holds the kind of each notice it emitted and of each issue it
  returned. The recorder also lists the kinds the engine has: one notice kind
  for each notice hook of the engine class, and the issue kinds its source
  names. An issue's kind is a keyword where the issue is made, so an issue made
  with a kind that is no string literal ends the run.
- **Shared fixtures.** A fixture of a wider scope than one test is set up inside
  the first test that asks for it, and which test that is turns on how the tests
  are spread over the processes. A call such a fixture makes is recorded under
  the fixture's name, and each test lists the shared fixtures it asks for that
  made a call.
- **Commands with no record.** The recorder sees a command of the console script
  only when the helper's own `subprocess.run` starts it. The merge driver that
  git starts during a test's `git merge`, and a command a test starts by itself,
  reach a side with no record, and the replay does not hold them: the CLI suite
  does, by the tests' own assertions. The dispatcher counts every command of a
  test, and the result file lists each test that ran more commands than the
  recorder holds for it (`unrecorded`). A helper that does not hold the module
  it starts commands with as `subprocess` ends the run before a test. A whole
  recording that holds no helper command, though its tests ran commands, is an
  `unrecorded` finding.

A call has no command line, and is `unformed`, in these cases:

- An argument is no string or integer where the command takes one, or the call
  gives a parameter that no option of the command states.
- `read` is asked for a unit it has no option for.
- The test's clock gave two stamps, or a stamp that no instant renders as.
- The test left the clock running for a helper command (Blank clock, above).
- The call ran before the temporary folder was made, or it names the whole
  temporary folder.
- The wiki of an engine call, or the working directory of a helper command, lies
  outside the temporary folder: no copy holds that path.
- The helper did not capture a stream, or the command did not end.
- A tree cannot be copied.

The replay adds two cases: a command that cannot be started on the trees, and a
record whose temporary folder lies outside the folder of the recording. The
replay removes that folder and places the trees there, so it takes no path
outside its own work from a record.

### Playing a Call

- **Place.** For each side the trees of the call are cloned from the copy made
  before the call to their own paths, and the temporary folder of the call's
  process holds nothing else. Sealed paths get their true modes back. The side
  runs the command under the recorded environment and working directory, with
  its own variables set over them.
- **Order.** The calls of one pytest process may name the same paths, so they
  are replayed one after the other. The calls of two processes share no path and
  run side by side.
- **Compared.** The scans cover the temporary folder of the process. Paths at or
  below a `.git` folder are left out: a copy leaves each index stale, and each
  side refreshes it as it goes. So the replay does not hold what a command
  writes there, such as the merge driver that `init` registers in the
  repository's config. The CLI suite does: its tests of `init` and `config`
  assert on the config. The cache rule is applied to every wiki whose cache
  folder a side holds before or after the command, and to the wiki of an engine
  call.
- **Exit codes and notice.** A replayed call brings no list of allowed exit
  codes and no notice rule of its own. Fidelity holds v1's side to the test, and
  the comparison holds the other sides to v1: a side prints the clock notice
  exactly when v1's command did.
- **Read-only.** `lint`, `read`, `match`, `map`, `search` and `update --check`
  are held to the read-only rule of Comparison.

### Fidelity

A replay that runs another scenario than the test's call can still compare equal
on both sides, and it then says nothing about the test. So v1's command line
must do what the call did:

| The call                 | v1's command line                                                                                                                                                                                                                                                                 |
| ------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| raised an error          | exits 2, and its stderr ends with `Error: ` and the error's text                                                                                                                                                                                                                  |
| `update` returned a list | exits 0 and prints the count of the list; under `--check` it exits 1 for a list that is not empty, and names the list in order                                                                                                                                                    |
| `lint` returned issues   | exits 1 for a list that is not empty, and the issues of its JSON document have the texts of the list, in order                                                                                                                                                                    |
| `read` returned text     | exits 0 and prints the text                                                                                                                                                                                                                                                       |
| `map` returned text      | exits 0 and prints the text; for an empty text it prints nothing, that the wiki is empty, or that no entries match                                                                                                                                                                |
| `new` returned a path    | exits 0 and names the path                                                                                                                                                                                                                                                        |
| `search` returned hits   | exits 0 and prints as many, or exits 1 for none                                                                                                                                                                                                                                   |
| `match` returned hits    | exits 0 and prints as many lines, or exits 1 for none                                                                                                                                                                                                                             |
| emitted notices          | prints each notice, in the call's order: on stderr for `update` and `map`, among the notes of the document for `lint`; under `--check`, `update` words the notice of each change it would make as pending (`Would add link: <link> in <index>` for `New link: <link> in <index>`) |
| was a helper command     | has the same exit code and the same two streams, read as text the way the helper read them                                                                                                                                                                                        |

Every call is also held to its trees. The manifest the command leaves must be
the one the copy made after the call holds, and the command must write the paths
the call wrote. Cache folders and `.git` folders are left out of both. A copy
keeps a path's modification time and not its inode, so "wrote" means here: the
path was made or removed, or it is no folder and its modification time or its
content changed. Both the test's trees and the command's are read that way.

A call that breaks a row is `unfaithful`. An unformed or unfaithful call is a
finding under its test, never a skip, unless the routing table names the test.

### Routing

`parity/routing.toml` is the routing table: the tests of v1 that neither the CLI
suite nor the replay holds, each with the check that holds it in their place.

```toml
[[route]]
tests = ["tests/test_core/test_x.py::test_name"]
to = "rust"
target = ""
crate = ""
cite = ""
reason = "<why the replay cannot hold the tests>"
```

- **Tests.** The id of a test function routes every parameter set of it; an id
  with its parameters routes that one.
- **To.** `rust`: a test that the second engine brings holds the tests, in its
  own suite or over its repository. `probe`: a function of its probe does.
  `replay`: the replay will, once the recorder has a command line for the method
  the tests call. `dropped`: nothing does. `target` names the test or the
  function, and is empty until it exists. For a `replay` row it names the
  command the row waits for, which is one a second engine ports: any command of
  v1 but `trust`.
- **Crate.** A `probe` row whose `target` is empty names the crate whose port is
  to answer for its tests, as a Rust path names it, so the function differential
  knows which crate the tests wait on. No other row names a crate.
- **Cite.** A dropped row cites what it rests on: the id of a registry entry,
  the id of the test that replaces the dropped ones, or a part of v1 that a
  second engine does not have (`trust`, `hooks`, `frontmatter memo`,
  `loader choice`, `Python API`). A test of the CLI suite that the replay cannot
  hold cites itself: the suite holds it by its own assertions. No other row
  cites.
- **Refusals.** A table is refused when it holds a key other than `route`, a row
  that is no table, a field outside those above or of the wrong shape, a row
  with no test or no reason, a `to` outside the four, a dropped row that cites
  nothing it may cite, another row that cites, a `replay` row whose target is no
  command a second engine ports, a `probe` row with no target whose crate is no
  member of the workspace, another row that names a crate, or one test in two
  rows.
- **Routed calls.** The calls of a routed test are replayed and compared like
  any other. A call with no command line and an unfaithful call are no findings
  there. A difference between the sides still fails the run.
- **Registry rows.** A row that cites a registry entry routes its tests for that
  entry's difference, so it covers the calls the entry is about (the table
  below) and no other call. For an entry with no classifier, what the sides
  differ in on such a call is the entry's difference, and it is listed in the
  result file only. An entry with a classifier says call by call what it
  explains: between two builds of v1 a call it excuses under the row's own entry
  is no `registered` finding, and any other difference still fails the run.
- **Shared calls.** A call a shared fixture made belongs to no one test, so no
  row covers it: it is held like the call of a test that is not routed.
- **Unneeded rows.** Where every call is replayed, a row for a test whose calls
  all replay as their commands, with no difference, is an `unneeded` finding:
  the replay holds that test. So is a row for a test whose format calls all give
  their outcome again. A row that cites a registry entry is needed while a call
  of its test is one the entry is about, whether or not two builds of v1 differ
  there.

| Entry | A call the entry is about                                                                                                                                                             |
| ----- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D1    | v1's command ends in a library's text behind a wiki-written prefix                                                                                                                    |
| D2    | the command line asks for a help page, or v1 answers it with a usage error                                                                                                            |
| D3    | v1 ran the command on input outside the supported set (Supported Sets, below), or v1 rejects its pattern as invalid in its last line and the judge calls that pattern outside the set |
| D6    | the call's trees hold a hook file, or the command is `trust`                                                                                                                          |
| D10   | the command is `install`                                                                                                                                                              |

Behind the malformed-settings prefix, a library's text is the text the judge's
`json.loads` raises with, as D1's classifier holds it (Classifiers, above). No
call is about another entry, so a row that cites one covers nothing.

### Format Calls

The recorder also records every call the format tests make to a public function
of `wiki.core.format`, whoever makes it: the test, or the engine under it. The
format tests are those of `tests/test_core/test_format.py` and the two tests of
`tests/test_core/test_update.py` that call a format function and nothing else
the recorder records. The outermost call counts. A record holds the function,
the arguments and the outcome as JSON, how often the call was made, and the
tests that made it. Equal calls are one record.

- **JSON form.** A string, a number, a boolean, `null` and a list are
  themselves. A tuple, a set and a mapping are objects marked with the key `~`,
  each with its `items`; a set lists its members in the order of their JSON
  text. An outcome is `returned` with the value, or `raised` with the error's
  type and text. A value with no such form, in an argument or in what the
  function returned, makes the call a `format` finding unless every test that
  made it is routed. Such a call is not made again.
- **Made again.** With no second engine the replay makes every recorded call
  again, in a fresh interpreter of v1's side, under each of the two hash seeds
  (`parity/plugins/parity_values.py`). A call that gives another outcome there
  than in its test turns on something its arguments do not hold, and is a
  `format` finding unless every test that made it is routed.

### Controls

With no second engine, and no `--test`, a replay ends with two controls on its
own recording. Each doctors the replay and must be reported.

| Control | Doctored                                                                                                              | Must show as                        |
| ------- | --------------------------------------------------------------------------------------------------------------------- | ----------------------------------- |
| `argv`  | the argument mapping: every `update` call that found pending changes under `--check` runs without the option          | every one of those calls unfaithful |
| `side`  | one side: a wrapper changes one thing behind the first faithful call that may write, in one replay for each row below | exactly the differences of that row |

| The wrapper                                                              | Must show as                      |
| ------------------------------------------------------------------------ | --------------------------------- |
| changes one byte of stdout                                               | `stdout`                          |
| writes one more file                                                     | `tree` and `touched` on that file |
| changes one byte of a file the command leaves alone, and keeps its times | `tree` on that file               |
| changes the mode of that file                                            | `tree` on that file               |
| writes that file again with the same bytes                               | `touched` on that file            |

A control that doctors no call, or that the replay does not report in full, is a
`control` finding.

### Supported Sets

A second engine supports a fixed set of regex constructs and of named zones, and
refuses input outside it (Registry, Classifiers). The replay confirms the set
against the calls v1's tests record: for each call it replays, it asks the judge
of v1's side about the inputs of D3.

- **Inputs.** Every `.wiki/settings.json` the call's trees hold before the
  command, the value of `--settings` of an `init` command, and the pattern of a
  `match` command. A command line does not say which wiki it resolves to, and a
  wiki need not have a cache folder yet, so every settings file of the trees
  counts: a call beside a wiki with such settings is listed too.
- **Outside.** A call that v1 ran, with exit code 0 or 1, on input the judge
  calls outside the set is listed in the result file (`outside`) with the
  judge's reasons. A command that v1 refuses by itself is not listed: no engine
  runs it.
- **Finding.** Each such call is an `unsupported` finding, unless the routing
  table drops its test under D3. So a test that depends on input outside the set
  is either named in the table or fails the replay, and a change to the set
  shows at once in which tests it reaches.
- **Not judged.** A test that records no call gives the replay no input to
  judge, so the set is not confirmed against it. The tests of the naming and
  timestamp settings that the routing table sends to `probe` are of this kind.

### Homes

With no second engine, and no `--test`, a replay ends with an account of v1's
tests: each has one home, the part of the harness that holds a second engine to
it.

- **Tests.** The tests are those pytest collects from the root of the oracle
  checkout under v1's own settings: every test file and every doctest. The
  harness's own tests on v1's branch (`tests/test_parity`) are left out. v1's
  settings leave out the one test that downloads from the network: it is not
  collected and has no home here, and runs once for each release candidate, on
  each side.
- **Homes.** A test takes the first home that holds it.

| Home     | Holds a test when                                                                                   |
| -------- | --------------------------------------------------------------------------------------------------- |
| `routed` | the routing table names it                                                                          |
| `suite`  | it is a test of the CLI suite that ran a command, by itself or through a shared fixture it asks for |
| `replay` | a call of its own replays as its command                                                            |
| `format` | it made a format call that has a JSON form, and every format call it made gives its outcome again   |

- **Homeless.** A test with none of these is a `homeless` finding. It runs v1's
  Python code and nothing the harness can run on a second engine, so a row of
  the routing table has to say what holds it.
- **Skipped.** A test that v1 skips on the host, before it shows a home, is
  listed as skipped and is no finding: it shows its home on a host that runs it.
- **The table.** The account holds the routing table to the tests in turn. A row
  that names a test v1 does not have is an `absent` finding. A dropped row that
  cites a test must cite one the CLI suite holds, or it is a `cite` finding. A
  `replay` row whose command the list of ported commands names, whole or in
  part, is a `waiting` finding: the recorder was to have a command line for the
  tests' method by then.
- **Counts.** The run prints, and the result file records, how many tests have
  each home, how many the table sends to each place and how many the host
  skipped.

### Kinds

`parity/kinds.toml` is the kind list. It gives every notice kind and every issue
kind of v1 one home: a test of v1, or `perturbation` for a kind that the
perturbation puts into the trees it changes.

```toml
[notices]
link_add = "tests/test_core/test_x.py::test_name"

[issues]
broken_link = "perturbation"
```

- **Refusals.** A list is refused when it holds a key other than the two tables,
  a table of another shape, or a home that is neither `perturbation` nor a test
  id.
- **Every kind.** With no second engine, and no `--test`, the replay holds the
  list to the kinds the recorder found in the engine. A kind of the engine that
  the list lacks, and a kind of the list that the engine lacks, are `kind`
  findings.
- **A test for a home.** The replay holds the kind when a call of the test
  replays as its command and the command shows the kind. A `lint` command shows
  the kinds its JSON document names, for its issues and its notes. Any other
  command shows a notice kind when it prints, on stderr, the text of a notice of
  that kind which the call emitted in its test. A home that shows nothing of its
  kind is a `kind` finding.
- **A routed home.** A kind that only a routed test meets has that test for a
  home, if the table sends the test to `rust` and the test met the kind in a
  recorded call: the test of the second engine that takes the test's place holds
  the kind. A home routed anywhere else is a `kind` finding.
- **Perturbation.** The replay does not judge a kind whose home is the
  perturbation. The perturbation's own run answers for it (Perturbation, Kinds).
- **Counts.** The run prints, and the result file records, how many kinds of
  each family have each sort of home.

A run passes when it has no difference and no finding:

| Finding                                   | Means                                                                     |
| ----------------------------------------- | ------------------------------------------------------------------------- |
| `failed`, `error`, `identity`, `untraced` | The tests did not run under the recorder as v1 runs them (CLI Suite).     |
| `unformed`                                | No command line states a call of the test.                                |
| `unfaithful`                              | v1's command line does not do what a call of the test did.                |
| `registered`                              | A registry entry excused a call between two builds of v1.                 |
| `unsupported`                             | v1 ran a call on input outside the supported set.                         |
| `unneeded`                                | The routing table names a test the replay holds.                          |
| `homeless`                                | A test of v1 has no home.                                                 |
| `absent`, `cite`, `waiting`               | A row of the routing table is not borne out by v1's tests.                |
| `kind`                                    | The kind list lacks a kind, or a home does not show its kind.             |
| `unrecorded`                              | The tests ran commands, and a whole recording holds none of the helper's. |
| `format`                                  | A format call has no JSON form, or gives another outcome when made again. |
| `control`                                 | A doctored replay was not reported.                                       |

A test that is skipped, or fails as its mark expects, records no call. The
result file lists it with its outcome, and it is no finding of the replay.

## Gates

A gate is the harness run whole on the corpora: its layers, one after the other,
each timed. `python -m parity gate` runs one, and `parity/gate.py` names its
layers. A layer is one harness command, or that command once for each corpus,
and every command of a gate is a step: a process of its own, with a work folder,
an output folder and a log below the gate's.

- **Full gate.** It first checks the harness with v1 alone: the registry check,
  the replay of v1's tests with its controls, the function differential and the
  fixed sample of the merge history, replayed whole against the cache. With an
  engine it then compares v1 with the engine on the corpora, on the fixture
  families and on the perturbation in both modes, each run holding the clean
  check of the self-check (Self-Check, Where it runs), and function by function
  on the blocks, the indexes and every page of the corpora: both runs of the
  function differential pass `--pages`, and the engine's draws no case
  (`--cases 0`), since CI and the nightly job hold the engine to v1 on drawn
  cases. It then holds the engine's `update` and the Markdown formatter to a
  fixed point on each corpus (Formatter Fixed Point). With no engine the
  self-check, the fixture families and the perturbation in both modes run with
  v1 alone in their place. It ends with the whole merge history: v1 alone on
  every merge the cache does not hold, which stores them, then the engine on
  every merge.
- **Doctored checks.** Whether a doctored difference is caught turns on the
  harness's code, not on the wiki, so a full gate with an engine runs the
  doctored checks on the fixture families and on the matrix of one corpus, the
  first of `--loop` (or the first corpus with no loop), and on every corpus only
  where the comparison code moved since they last passed on every corpus. The
  comparison code is what the doctored checks reach in the harness
  (`parity.gate.reached`, by `parity.reach`): a change to any definition they
  run moves its digest, and a change elsewhere leaves it. `parity/doctored.toml`
  records the digest they last passed on every corpus with; a full gate whose
  digest differs runs them everywhere, and with no digest recorded every full
  gate does. The record moves only after such a gate passed, in a change of its
  own, so the change that moves the code never records it.
- **Doctored digest.** Its roots (`_DOCTORED`) are the snapshot the checks run
  on, the clean check's records, the checks, and v1's side, whose programs run
  each command and answer the classifiers. `parity/reach.py` walks them. A
  definition reaches each definition of the harness it names, the whole of a
  module it runs as a program (it names the module's `__file__`, as v1's side
  names the launcher and the judge), and a file of the harness's folder it names
  by its file name. A class counts whole, and the harness annotates every
  parameter, so a definition names the class of each object it takes. A name a
  function binds is its own. A name of a module outside the harness counts by
  the import that binds it. The statements of a module that bind no name, and
  its import of `__future__`, count with each of its definitions; docstrings,
  comments and layout are no part of one, since each definition counts as the
  source Python writes back from it (`ast.unparse`). The walk follows names a
  definition spells, so a definition the checks reach only by a name built at
  run time joins the roots. It refuses what it cannot read rather than skip it:
  an import of every name of a harness module, an import of the harness that
  binds no module of it by its own name, an import of a used name from a part of
  the harness it does not read (a subpackage, or a name of the package itself),
  and a string in an annotation outside `Literal[...]`. The walk is wide: the
  checks run the matrix, so its case data and the scan's tuning move the digest
  too. A test changes a copy of the harness: an edit to the judge or the
  launcher moves the digest, and one to the gate or the command line leaves it.
  A change to a rule of the walk changes this rule and the tests of
  `parity/tests/test_reach.py` in the same commit.
- **Daily gate.** The comparison with the engine on fresh snapshots, each run
  holding the clean check, without the loop of fresh seeds, the doctored checks
  and the function differential, so it reads no page as a case, and the merges
  made since the last gate: the engine on every merge the cache does not hold,
  against v1 as it runs there, and then v1 alone on those merges, which stores
  them.
- **No engine.** Without `--engine` a gate has no layer that compares two
  engines, and says so. A full gate is then the check of the harness and the
  fill of the cache, and a daily gate the fill alone.
- **Oracle.** Every gate starts with `oracle check`, so a gate fails while this
  branch is not level with v1. The check reads the remote-tracking references:
  fetch first.
- **Loop.** `--loop LABEL` (repeatable) names the corpora whose wikis the loop
  of fresh seeds runs on, `--fresh N` seeds each (default 200). The first of
  them also takes the registry check, which one corpus proves; with none, the
  first corpus of the gate takes it and no loop runs.
- **Order.** The layers run one after the other, so the time of a layer is its
  own. The steps of a layer run side by side. `--jobs N` bounds how many steps
  run at once, and is handed to the commands that run several trees or merges at
  once. It also bounds the threads a scan hashes files in: each step of a layer
  takes its share of the jobs, `N` divided among the steps that run at once,
  through the variable `PARITY_HASH_THREADS`, and a command that scans several
  trees at once (`perturb loop`, `merges`) divides its share among them, each
  scan at least one thread. Where the variable is unset, such a command's own
  job count is its share, so each tree hashes in one thread, and a command that
  scans one tree at a time hashes in eight, so such a step run alone, outside
  `gate`, is bounded only where its runner sets the variable. A side's own
  processes take what they take: v1 is one process, and the engine's threads are
  its own.
- **Times.** For each step the gate records the exit code, the seconds on the
  clock, and the processor seconds of the command with every process it waited
  for, which are the sides it ran. For each layer it records the seconds from
  its first step's start to its last step's end, the sum of its steps' processor
  seconds, their quotient (how many processors the layer kept busy) and the
  host's load average when the layer started and when it ended. Other work on
  the host shows in the load, stretches the seconds and can add processor
  seconds too; time a gate on a host that does nothing else.
- **Result.** `<out>/gate.json` holds the gate, the engine, the corpora, when it
  started, the host, the digest of the comparison code with the one
  `parity/doctored.toml` records (which a full gate with an engine also prints),
  and one row for each layer with its steps and their arguments. It is written
  again as each layer ends, so a gate that is cut short leaves the layers it
  ran. A step writes its results to `<out>/<layer>/`, or
  `<out>/<layer>/<corpus>/` where the layer has a step for each corpus, and what
  it prints to a file of that name with `.txt`.
- **Exit code.** Every layer runs, whatever the one before it showed. A layer
  ends 0 when every step exited 0, 1 when a step exited 1 and none ended any
  other way, and 2 otherwise: a step that a signal ended is an error. The gate
  exits with the highest of its layers' codes. It exits 2 with a message, before
  a step runs: on a corpora or sides file of the wrong shape, on an unknown
  corpus or side, on a corpus named twice, on a `--loop` corpus the gate does
  not run on, on a count below one, on a work folder that exists, and on a Rust
  side whose checkout differs from its commit (Sides, Uncommitted edits). It
  claims its work folder by making it in one step, once the layers are planned,
  so two gates started together never share one. A gate that passed removes its
  work folder; one that did not leaves the trees its steps kept.

| Layer                   | Part         | Gate                              | Command                                                                      |
| ----------------------- | ------------ | --------------------------------- | ---------------------------------------------------------------------------- |
| `oracle`                | `oracle`     | both                              | `oracle check`                                                               |
| `selfcheck`             | `self-check` | full, with no engine              | `selfcheck --side oracle`, a step for each corpus                            |
| `registry`              | `self-check` | full                              | `registry --side oracle` on one corpus                                       |
| `replay`                | `self-check` | full                              | `replay`                                                                     |
| `probe`                 | `self-check` | full                              | `probe --corpora`                                                            |
| `fixtures`              | `self-check` | full, with no engine              | `fixtures`                                                                   |
| `perturb-corpus`        | `self-check` | full, with no engine              | `perturb corpus`, a step for each corpus                                     |
| `perturb-loop`          | `self-check` | full, with `--loop` and no engine | `perturb loop --corpora` on the loop's corpora, with `--fresh`               |
| `merges-sample`         | `self-check` | full                              | `merges --sample --cache --whole`                                            |
| `matrix`                | `corpora`    | both, with an engine              | `matrix --engine ENGINE`, a step for each corpus; `--doctored`               |
| `fixtures-engine`       | `corpora`    | both, with an engine              | `fixtures --engine`; `--doctored` in a full gate                             |
| `perturb-corpus-engine` | `corpora`    | both, with an engine              | `perturb corpus --engine`, a step for each corpus                            |
| `perturb-loop-engine`   | `corpora`    | full, with both                   | `perturb loop --engine --corpora` on the loop's corpora                      |
| `probe-engine`          | `corpora`    | full, with an engine              | `probe --engine --corpora --cases 0`                                         |
| `mdformat-engine`       | `corpora`    | full, with an engine              | `mdformat --engine`, a step for each corpus                                  |
| `merges-engine`         | `history`    | daily, with an engine             | `merges --engine --whole-sample --one-thread --cache --new`, before `merges` |
| `merges`                | `history`    | both                              | `merges --cache`                                                             |
| `merges-engine`         | `history`    | full, with an engine              | `merges --engine --whole-sample --one-thread --cache`, after `merges`        |

The cache of the merge history is keyed on the path a merge ran at. Every step
of a gate that replays merges is therefore handed one folder, `--at <work>/at`,
so the engine's layer reads what the layer of v1 alone stored, and the daily
gate's `--new` names only the merges no gate has stored. Every gate of a host
takes the same `--work`, or its merges run at other paths and it finds no entry.

### Daily Job

`python -m parity daily` runs the daily gate unattended and writes one result
file; `parity/daily.py` is the job. A scheduler outside the repository starts it
once a working day and names every path: the repository, the corpora file, the
cache, the work root and the result file.

- **Commit.** The job fetches the remote in the repository `--repo` and takes
  the newest commit of `v2` on which the build, docs, lint and tests workflows
  all passed: the newest run of each that a push started there is completed and
  succeeded (`gh run list`). A workflow that is queued or running has no
  conclusion, so its commit is not passing yet. A day with no newer passing
  commit takes the last one again, on fresh clones.
- **Trees.** The job's code runs from the checkout that holds it. Every step
  that reads the commit runs in the job's own worktree, `ROOT/daily/tree`,
  checked out detached at the commit: `cargo build --release --locked`, a probe
  of the binary's build id, `uv sync --only-group parity`, `oracle ensure` and
  `gate daily --engine rust`. So the harness that compares is the one the binary
  was built with, and its list of ported commands is the binary's. In the
  repository the job only reads, but for the fetch, which moves the
  remote-tracking references, and the registration of its worktree, which it
  makes from the repository the first time; no build or gate runs there.
- **Day.** Each day has a folder, `ROOT/daily/days/<name>`, named by the result
  file's name without its suffix. It keeps a copy-on-write clone of each corpus
  checkout, one for the corpora that share it, and a corpora file beside them
  that names the clones alone. The gate runs on that file, writes its results to
  the day's `gate/` and works in `ROOT/gate`, the work folder every gate of the
  host shares (Gates). The day also keeps each step's log.
- **Instant.** The cache keys an entry on the instant its merge ran at (History
  Cache), so every day runs at the harness's default instant, the one the gates
  that fill the cache run at, and the result names it.
- **Result.** The result file holds the commit, the binary's build id, the
  oracle commit, the instant, the clones and their corpora file, the seed the
  gate's perturbation drew for each corpus, the merges the gate replayed on the
  engine, where the gate's results are (v1's among them) and the cache. It holds
  each step with its command, its folder, its start, its end, its seconds, its
  exit code and its log; each layer of the gate with its exit code, its seconds
  and its steps; the count of differences, which is the length of every list of
  differences in the result files of the day, a merge's own list standing for
  those of its stages; and the disk the day takes. It is written after each
  step, so a job that is cut short leaves the steps it ran.
- **Status.** `passed` when every command of the day exits 0, `differences` when
  one exits 1 and none ends any other way, `error` when a step of the job or of
  the gate ends in an error (a command a signal ended among them), and `skipped`
  when no commit passed or `ROOT/gate` exists: another gate holds it. The job
  looks for `ROOT/gate` before the checkout and again just before the gate; the
  next check that finds it held after a skipped day ends that day in `error`,
  since a gate that was cut short leaves it for good. The job exits 0, 1, 2 and
  0 for the four. Only `differences` opens triage.
- **Gate work.** A gate that failed leaves its trees in `ROOT/gate`, which the
  job moves into the day's `gate-work`, so the next gate can start; merges a
  rerun replays leave theirs, moved into `merges-work`. The job moves the folder
  only when the step made its results folder in the day (`gate/` or `merges/`),
  which the harness makes only once it has found no work folder in its way; a
  folder another gate made stays where it is. A rerun's merges do not run while
  another gate holds `ROOT/gate`, and their step ends in an error. A gate claims
  `ROOT/gate` in one step, so two gates never share it; a rerun's merges only
  look for it, so a gate that starts in the seconds between that look and their
  start still meets them there.
- **Rerun.** `--rerun RESULT --commit COMMIT` runs a stored day again on the
  build of another commit: the gate on the day's clones at the day's instant,
  then `perturb corpus` at each stored seed and `merges --commit` on the day's
  merges, with the engine against the cache, at `ROOT/gate/at`. The gate itself
  draws fresh seeds and replays only merges the cache does not hold, so it would
  hold the build to neither. A rerun is a day of its own, with a result file
  that names the stored one, and its stored day must be a day of the same work
  root.
- **Guards.** The job exits 2 with a message before a step runs: on a work root
  that is a link, no folder or open to other users, on a work root, a cache or a
  result file that lies in the repository or in a corpus checkout, on a result
  file or a day that exists, on a stored day of another work root or whose
  corpora are not clones it kept, and while another job holds the lock
  `ROOT/daily/lock`. A worktree that holds a change, or a build that leaves a
  path it reads differing from the commit, ends the day as an error before the
  gate. The job reads only the stdout of a command whose output it parses, so a
  warning on stderr never joins it. The job and every process it starts run at
  least 10 nice.
- **Disk.** The day folders are kept. The result holds the size `du` gives the
  clones, the day and every stored day, which counts each block a clone shares
  with its checkout again, and two estimates of what the volume gave: the fall
  in its free space while the clones were made (`taken`) and over the whole day
  (`taken_day`). A clone shares its blocks until one side changes them, so a day
  costs little until its checkout or its gate changes blocks; every other
  process that writes to the volume meanwhile counts in both estimates, so they
  are measured on a quiet host. A figure `du` could not take is `null`.

## Container

macOS keeps no two names that differ only in case and no name that is no valid
UTF-8, and link verdicts turn on the file system. The container is a Linux on a
host that is none: the Ubuntu release of the CI runners, not their image.
`python -m parity container` builds its image from `parity/Dockerfile` and runs
one command in a fresh container.

- **Image.** The Ubuntu release of the CI runners, with that release's own git,
  uv, gawk, mawk and the system zone files, and a user of its own, because v1's
  tests of unreadable files need a user that is not root. The git version and
  the processor architecture are the image's and the host's, not the runners':
  every result file records the git it ran. It holds no file of the repository,
  so it is built with no context. Its tag is a digest of the Dockerfile: a
  changed Dockerfile builds a new image. The base image and the packages are
  named by release, not by digest, so two hosts may hold other builds under one
  tag.
- **Clone.** A container reads the repository of the checkout the harness lies
  in, and never writes it. It clones that repository to its own file system,
  takes the remote-tracking branches as the host holds them, and checks out one
  commit: `HEAD` of that checkout, or the commit `--commit` names. So the clone
  holds what is committed, and an edit that is not committed does not reach it.
- **File system.** The clone, the oracle checkout that `oracle ensure` makes
  beside it, and every work folder below `/work` lie on the container's own file
  system, which keeps case and bytes. Nothing a side runs on is mounted from the
  host.
- **Environment.** The container installs the harness's dependency group, then
  becomes the command, which runs from the clone's root with the streams of the
  caller. The command builds the oracle with `oracle ensure`, as CI does.
- **Kept.** One volume, `wiki-parity-cache`, holds what uv downloads, so a
  second container starts fast. `--out DIR` gives the container a folder of the
  host as `/out`. Everything else is gone when the command ends.

## Contracts

The tool reaches a host as a package: by a pin of a release or of a commit of
the repository, under a distribution name that is looked up, with a version that
`wiki --version` prints, and as the `wiki` an installer puts beside the
interpreter. `python -m parity contracts` holds a built wheel and sdist to that.
It compares no two engines: the checkout the harness lies in states what the
files must be.

- **Package.** The wheel and the sdist are the files a build of this checkout
  made, the wheel for this host. The checkout states the version, in
  `Cargo.toml` and in Cargo's spelling, and the commit, which is `HEAD`. A wheel
  built over an edit that is not committed carries the commit all the same, so
  the run prints and records the paths that differ from `HEAD` among those a
  build reads (Sides, Uncommitted edits).
- **Scratch host.** Every installer and every `wiki` of a run sees one
  environment and inherits nothing else: a new home below the work folder;
  `PYTHONUSERBASE`, `PYENV_ROOT`, `PIPX_HOME`, `PIPX_BIN_DIR`, `CARGO_HOME`,
  `RUSTUP_HOME`, `UV_CACHE_DIR`, `UV_TOOL_DIR` and `UV_TOOL_BIN_DIR` below that
  home; an empty global git config; `UV_NO_CONFIG`, so uv reads no settings
  file, neither of a folder above the one it runs in nor of the system;
  `PYTHONDONTWRITEBYTECODE`, so an interpreter that lies outside the work folder
  keeps no bytecode of the pip a check runs from it; and a `PATH` of the
  system's folders and one folder that holds links to the caller's uv and git
  and nothing else. So no install reaches an interpreter, a cache or a toolchain
  of the user's.
- **No Rust.** The scratch host holds no `cargo`, and a run is refused when a
  system folder holds one. A build there is the build of a host with no Rust:
  the build backend fetches the toolchain the checkout pins, so it needs the
  network. It keeps that toolchain in the cache folder of the home, whatever
  `CARGO_HOME` and `RUSTUP_HOME` name. A build with a `cargo` at hand would
  prove nothing of such a host.
- **Venvs.** A check installs into venvs and folders of its own, below a folder
  of the work folder that carries its name, or into the folder of the scratch
  home that its installer keeps for a user, which no other check installs into.
  So each check stands alone. Every venv is made from the interpreter version of
  the `oracle` side, which uv fetches into the scratch home, and a check that
  installs into no venv runs the pip of that interpreter.
- **Working `wiki`.** A check that installs a `wiki` holds it to three things.
  `wiki --version` prints the version and a newline on stdout and nothing on
  stderr, and exits 0. `wiki install --project`, run in a new folder, exits 0
  and leaves in `.claude/skills` and in `.agents/skills` the files that
  `wiki/skills` holds at the commit, each byte for byte, and no other file. And
  both commands leave the identity record the check expects (Sides, Rust side):
  the engine, the version, and the build id the check names.
- **Findings.** A check that does not hold is a finding, one line for each thing
  it found. An installer that fails inside a check is that check's finding, with
  the end of what it printed, and so is a `wiki` that does not start: the run
  goes on to the next check. A step that is no part of a check, a venv or the
  build of v1's wheel, ends the run with an error when it fails. What each
  command of an installer printed is written to `<work>/contracts/logs/` as the
  command ends, so a run that ends in an error leaves it there.
- **Command line.** The command line is a contract too: exit codes, the document
  `lint --json` prints, two phrases of stderr, flags and variables. A check of
  the command line holds two `wiki`s to one of them: the `wiki` of a venv that
  holds the wheel, and the `wiki` of a venv that holds v1's wheel. The checks of
  the command line and the `upgrade` check share one build of v1's wheel, below
  `<work>/contracts/shared`, and each check of the command line installs it
  under the constraints file of the `oracle` side. Each `wiki` runs on wikis the
  check writes below its own folder, outside every repository: a small converged
  wiki of a root index, a page, and a folder with its index and a page, with
  what the contract needs over it. A contract v1 does not keep is a finding as
  much as one the wheel does not keep, under the side that breaks it, for the
  contract is v1's.
- **Waiting.** A check of the command line names the command lines it runs.
  While the list of ported commands (CLI Suite, Ported Commands) does not take
  each of them, by the dispatcher's rule, the check waits: it runs nothing and
  finds nothing. So a check of `update --check` runs whether the list ports the
  flag or the whole command. Five checks run commands the list does not take yet
  and are not built: once the list takes all their commands, each is a finding
  until it is.

| Check     | Holds                                                                                                                                                                                                                                                                                                                                                                                           |
| --------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `name`    | The wheel's metadata names the distribution `plasma-wiki`, and the interpreter of a venv that holds the wheel finds `plasma-wiki` at the version the wheel states.                                                                                                                                                                                                                              |
| `version` | `wiki --version` prints the bare version. Read as a Python version, that text is the version the wheel states: the binary prints Cargo's spelling (`2.0.0-dev.1`, `2.0.0-rc.1`), and an installer records the one Python normalizes it to (`2.0.0.dev1`, `2.0.0rc1`).                                                                                                                           |
| `native`  | The wheel holds `wiki` among its scripts, the `wiki` of a venv is that file byte for byte, and the file is no script: it does not start with `#!`.                                                                                                                                                                                                                                              |
| `venv`    | The `wiki` of a venv that holds the wheel is a working one, with the commit as its build id.                                                                                                                                                                                                                                                                                                    |
| `symlink` | So is that `wiki`, run through a symbolic link in another folder.                                                                                                                                                                                                                                                                                                                               |
| `space`   | So is the `wiki` of a venv whose path holds a space.                                                                                                                                                                                                                                                                                                                                            |
| `pip`     | So is the `wiki` of a venv that Python's own `venv` module makes, installed by the pip of that venv.                                                                                                                                                                                                                                                                                            |
| `user`    | So is the `wiki` that `pip install --user` puts below the user's base folder, for the interpreter outside every venv.                                                                                                                                                                                                                                                                           |
| `target`  | So is the `wiki` that `pip install --target` puts below a folder that is no environment.                                                                                                                                                                                                                                                                                                        |
| `pipx`    | So is the `wiki` that pipx links into its folder of commands. pipx runs from a venv that holds exactly the packages `constraints/pipx.txt` pins, and installs with its uv backend, which the check names: with its pip backend pipx fetches the newest pip of the index.                                                                                                                        |
| `tool`    | So is the `wiki` that `uv tool install` links into its folder of commands.                                                                                                                                                                                                                                                                                                                      |
| `run`     | So is the `wiki` that `uv run --with` runs by its name, from an environment uv keeps for the one command. The check runs uv over the interpreter outside every venv: over an environment in which a plasma-wiki 1.x distribution is installed, uv copies its `wiki` console script ahead of the wheel's, and that script runs 1.x.                                                              |
| `sdist`   | An install of the sdist builds a working `wiki` whose build id is empty: the build runs outside every checkout.                                                                                                                                                                                                                                                                                 |
| `upgrade` | Once with uv and once with the venv's own pip: v1's wheel is installed, then the wheel over it, then v1's wheel over that. After the first and the third install `wiki --version` prints v1's version and exits 0, and after the second the `wiki` is a working one. v1's wheel is built from the oracle commit as git holds it, and installed under the constraints file of the `oracle` side. |
| `lock`    | A project names `plasma-wiki` as its one dependency, from the repository of the checkout at the commit. `uv lock` records that commit as the source, `uv sync --locked` builds it, and the `wiki` of the project's venv is a working one with the commit as its build id, run from that venv and through a symbolic link in another folder.                                                     |

The checks of the command line, each of which holds the `wiki` of the wheel and
the `wiki` of v1's wheel to its contract:

| Check           | Holds                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| --------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `lint-exit`     | `lint` exits 0 on a clean wiki and 1 on a wiki with an issue, a page that no index lists. A command error, a name that names no folder of the wiki, exits 2 and prints one line on stderr: `Error: ` and its message.                                                                                                                                                                                                                          |
| `update-exit`   | `update --check` exits 0 on a wiki with nothing pending and 1 on a wiki with a change pending. A command error exits 2 and prints one line on stderr: `Error: ` and its message.                                                                                                                                                                                                                                                               |
| `lint-json`     | `lint --json` prints one JSON document on stdout, an object of `issues`, `notes` and `summary`. Each entry of `issues` holds the severity `issue` and each of `notes` the severity `note`, and every entry holds a `kind` and a `text`. `summary` holds the count of each list. A link to a page the wiki does not hold has the kind `link_stale`: by default a note, and `lint --json` exits 0; under `lint.strict` an issue, and it exits 1. |
| `excluded`      | `lint NAME`, with a name inside an excluded folder, exits 2 and prints one line on stderr that opens with `Error: Path is inside an excluded directory: ` and the name as Python's `repr` gives it. For a dot folder the line ends there; for a folder a pattern of the settings excludes, a space and what excludes it follow.                                                                                                                |
| `encloses`      | `lint`, run in the folder that holds a wiki's root, where an index lies and no settings file, exits 2 and prints one line on stderr: `Error: Path encloses the wiki at: <root>; run the command from that declared root.`, where `<root>` is the resolved path of the wiki's root.                                                                                                                                                             |
| `path`          | `lint` run at the root `DIR` of a wiki with a note exits 0, and `lint --path DIR` and `lint --path=DIR`, run from a folder outside the wiki that does not hold its root, print and exit as it does.                                                                                                                                                                                                                                            |
| `subtree`       | The name of a folder of the wiki scopes `lint` and `update --check` to that folder: on a wiki whose root holds a pending page, each exits 1, and given the name of a folder with nothing pending, 0.                                                                                                                                                                                                                                           |
| `config-dir`    | In a folder below one that holds `.wiki/settings.json`, `lint` takes that folder for the wiki's root. With `WIKI_CONFIG_DIR` naming that folder's `.wiki`, where the settings file of the trust store then lies, `lint` finds no wiki: it prints and exits as in a folder no wiki encloses.                                                                                                                                                    |
| `init-settings` | `init NAME --quiet --settings JSON`. It waits on `init`, and is not built.                                                                                                                                                                                                                                                                                                                                                                     |
| `config-path`   | `config --path DIR`. It waits on `config`, and is not built.                                                                                                                                                                                                                                                                                                                                                                                   |
| `offline`       | `OFFLINE_MODE`, which `init` and `config` read. It waits on both, and is not built.                                                                                                                                                                                                                                                                                                                                                            |
| `driver`        | The merge driver `init` and `config` register in git's config, as one line. It waits on both, and is not built.                                                                                                                                                                                                                                                                                                                                |
| `attributes`    | The lines `init` and `config` write in `.gitattributes`. It waits on both, and is not built.                                                                                                                                                                                                                                                                                                                                                   |

## Format Map

A second engine ports v1's format functions one for one, and runs every pattern
v1 runs. `parity/format_map.toml` is the format map: it names the home, in the
second engine, of each function of v1's format modules and of its helper modules
of text, and of each pattern text v1 hands to `re`. `python -m parity formatmap`
holds the map to v1 at the oracle commit, so a function or a pattern that v1
gains has no home until the map names one. It compares no two engines.

```toml
[function."wiki.core.format.repair_frontmatter"]
rust = "wiki_format::frontmatter::Frontmatter::repair"
probe = "repair_frontmatter"
note = "<why the home is not one function of v1's name>"

[function."wiki.core.format.run_scoped"]
dropped = "<why the second engine has no counterpart>"

[[pattern]]
literal = '^(?:[&!]\S*\s+)+'
sites = ["wiki.core.format.strip_blank_lines"]
rust = "wiki_format::patterns::PROPERTIES_THEN_SPACE"
probe = "PROPERTIES_THEN_SPACE"

[[pattern]]
template = '{key_line}[^\S\n]*(.*)$'
flags = "MULTILINE"
sites = ["wiki.core.format._read_field_lines"]
rust = "wiki_format::patterns::key_value"
probe = "key_value"

[[pattern]]
literal = '|-(?:[ \t].*)?\n'
sites = ["wiki.core.format._read_field_lines"]
rust = "wiki_format::patterns::ITEM_ARM"
piece = true
```

- **Sources.** The walk reads every Python module of v1's package from git's
  objects at the oracle commit, so no file of a checkout answers for v1.
- **Functions.** The map lists the functions and classes that `wiki.core.format`
  and `wiki.util.markdown` define outside every function and class, the two
  modules the format crate ports, and those of `wiki.core._tzif`, the judge of a
  zone file, and of `wiki.util.str`, `wiki.util.json`, `wiki.util.re` and
  `wiki.util.glob`, the helpers of text, which the other crates port, each by
  its qualified name. One that a module defines under a condition is listed like
  any other. A function inside another and a method belong to what holds them.
- **Pattern texts.** A pattern text is a string that reaches the pattern
  argument of a function of the standard `re` module: `compile`, `search`,
  `match`, `fullmatch`, `findall`, `finditer`, `split`, `sub` or `subn`. The map
  lists the texts of every module of the package. The walk follows the argument
  back through what the source states: a name to every value the enclosing
  function, or else the module, binds it to; a call of a function of the same
  module to every value it returns; a conditional to both arms. Each string on
  the way is one text, and an empty one is none. Neither is `None`, nor a
  compiled pattern: the call that compiled it has its own text.
- **Names.** The walk reads the value of a name from an assignment to the name
  alone and from the default of a parameter. A name bound in any other form is a
  template of that name beside the values the walk does read, so the form shows
  as a finding: an assignment that adds to the name or unpacks into it, a loop,
  a `with`, an `except`, a `match`, an import, a definition, and a name a
  function declares `global` or `nonlocal`.
- **Wrappers.** A parameter of a top-level function that reaches a pattern
  argument makes the function a wrapper, as `quiet_compile` of `wiki.util.re`
  is. The parameter stays a template at the wrapper, and the walk follows it on
  to what each call of the wrapper states for it, by position or by name, with
  the caller as the site and under the flags the call states. A top-level
  function that passes a parameter on to a wrapper is one too. A call is
  followed where the caller's module resolves it by name: a function of the
  module, a name it imports, with a relative import read against the module's
  package, or a dotted path that opens with a name it imports. A name that a
  scope between binds to anything else is no such call. A call that spreads its
  arguments is a template of the call. A method that takes a pattern is not
  followed to its callers, since a call on an instance is not resolved by name:
  its parameter stays a template at the method.
- **Literal and template.** A text the source spells whole is a `literal`, read
  as the interpreter reads it: a row states the pattern, not its Python
  spelling. An f-string is a `template`: a value v1 has only at run time stands
  in braces, as the expression that gives it, and a brace of the pattern itself
  is doubled. The values an f-string holds are followed like an argument, so the
  pieces a pattern is built from are texts too. An argument the source does not
  trace, such as a pattern the function is handed, is a template of that one
  expression.
- **Piece.** A text that reaches `re` only as a value an f-string holds is a
  piece, and its row states `piece = true`. v1 never runs a piece by itself, so
  a piece has a home and no probe.
- **JSON.** A text that TOML cannot hold, half a surrogate pair among them, is
  stated as a JSON string in a row marked `json = true`.
- **Flags.** `flags` names the flags the text is compiled under: their long
  names in sorted order, joined by `|`, or the expression in braces where v1 has
  them only at run time. One text under two sets of flags is two rows.
- **Sites.** `sites` lists where v1 names the text: the module-level name it is
  bound to, and every function that spells it, names that name or hands it to a
  wrapper, each by its qualified name. A pattern that a module spells outside
  every function and binds to no name has the module for its site. One text is
  one row, whichever modules spell it.
- **Loader.** v1 reads a block with PyYAML, which holds patterns of its own: one
  for each tag its resolver gives a scalar with no tag, the one by which its
  constructor reads the parts of a timestamp, and the class of the characters
  its reader refuses. v1 names none of them in its sources, so the walk lists
  none, and a second engine that runs one has a row for it all the same. Its
  `library` names where the installed loader holds the text, in place of
  `sites`, and the row is a literal with a home and no piece. The check of the
  map passes such a row by; the run of the probe holds it to the installed
  loader (Function Differential).
- **Home.** `rust` is the Rust path of the home, by the module that defines it,
  or a list of paths for a function the second engine splits. A path opens with
  a crate of the workspace, and one that names a crate alone waits for the
  layout of that crate. `dropped` takes the place of `rust` where the second
  engine has no counterpart, and gives the reason. `probe` is the name the
  engine's probe answers under: every pattern with a home has one unless it is a
  piece, and so has every function with a home whose name opens with no
  underscore. Two pattern rows share a probe name only where they share a home.
- **Operations.** `operations` lists the operations of `re` v1 calls on the
  pattern, one or more of `search`, `match`, `fullmatch` and `finditer`, each
  once: a call of `search`, `match` or `fullmatch` is that operation, and one of
  `finditer`, `findall`, `split`, `sub` or `subn` is `finditer`, whose matches
  each of them steps through. A pattern v1 calls in more than one way at its
  sites lists each, and a pattern of the loader lists those the loader calls.
  The walk finds them for a text of v1: those of the functions of `re` it
  reaches, and for a compiled text the methods called on the compiled pattern,
  on the call itself or on the name the call is bound to, and on what a wrapper
  that returns it gives. A row with a probe states them, but for a pattern a
  caller gives whole, which the probe answers as a function that says what it
  compares. The probe answers a pattern by these alone: an operation v1 never
  calls is none of v1's behavior, and `re` can run past any limit of time on it,
  as `fullmatch` does with the extent of a valued field, which v1 only searches
  with, on lines each indented a space more than the last: it splits every
  indent every way before it fails.
- **Rewrite.** `rewrite` is a pair: a piece of v1's text, and the piece the
  engine's text holds in its place, which matches what v1's piece matches, with
  the same groups. A row states one where v1's form would run the engine on a
  path it cannot finish, such as a lookaround the backtracking engine runs over
  a whole block, and its note says why. The engine's text is v1's with the piece
  replaced, and the probe still holds each operation the row states to what `re`
  finds with v1's text. A row with no probe states none.
- **Note.** By default a function's home is one function of v1's name, less the
  underscores it opens with. A home of another name, a home in more than one
  place and a home that two functions share each state why in `note`.
- **Refusals.** A map is refused when it holds a key other than `function` and
  `pattern`, a row with an unknown field or a field of the wrong shape, a row
  with both `rust` and `dropped` or with neither, a Rust path that opens with no
  crate, a dropped row or a piece with a probe, a row that lacks the probe or
  the note the rules above ask for, a pattern row with no text, with both forms
  or with no site, a row with a probe that states no operations but for a
  pattern a caller gives whole, a row with no probe or for such a pattern that
  states some, or others than one or more of the four, each once, a row that
  states a rewrite and no probe, or one that is not two texts that differ, the
  first of them not empty, two rows that state one text under the same flags, a
  probe name that stands for two homes, or a row that names both sites and a
  place of the loader, or a place of the loader on a template, a piece or a
  dropped row.
- **Findings.** A function or a text of v1 with no row is a finding, and so is a
  row for a function or a text v1 does not have, a row whose sites are not the
  text's, a row that marks a piece where v1 has none or none where v1 has one,
  and a row whose operations are not those the walk finds v1 calls on the text.
  Each finding is one line that says what the map must state, with a text
  spelled as a row spells it. The command exits 0 when there is none, 1 when
  there is one, and 2 on a map it refuses.

## Narration Table

From the 2.0 switch a second engine writes only a command's product on stdout,
and its narration (`Updated 3 files.`, `Installed wiki -> <path>.`) on stderr.
`parity/narration.toml` is the narration table: each call site of v1 that writes
to stdout, marked `product` or `narration`. The comparison of the switch maps
v1's own streams by it, so the switch changes one route and no call site. A
change that ports a command adds a row for each of its call sites.

```toml
[[site]]
function = "wiki.cli.cmd.wiki.install._install"
text = "f'Installed {skill.name} -> {dest}.'"
command = "install"
route = "narration"
```

- **Call sites.** `python -m parity narration` walks v1's sources as git holds
  them at the oracle commit, as `formatmap` does. A call writes to stdout when
  it is an `echo` or a `secho` (of `typer`, of `click`, or by its bare name)
  that is not given `err=True`, a `print` given no `file` but `sys.stdout`, or a
  `write` or `writelines` of `sys.stdout` or its buffer. An `err` that is not
  plainly true may write to stdout, so it counts. The help page and the usage
  errors that the parser prints are its own, not v1's call sites.
- **Rows.** A row names the function that holds the call, as its qualified name;
  the text it writes, as `ast.unparse` spells its positional arguments; the
  command it writes for; and its route. Where one function writes one text at
  several call sites, `occurrence` numbers them in source order, from 1.
- **Commands.** A call site writes for the command its function, or a function
  it is nested in, registers with the `command` decorator, or for the root
  option whose `callback` its function is: `--version`. A call site of no
  command has none.
- **Checks.** Every call site of a ported command (Ported Commands) has a row,
  and so does every call site of no command, which a ported command may reach
  through a helper. Every row names a call site of v1, of the command the row
  names. A row of a command that is not ported yet is held to its call site too.
  The command exits 1 on a finding.
- **Refusals.** A table is refused, with exit 2, when it holds a key other than
  `site`, a row that is no table, a row that lacks a field or holds one other
  than those above, a field of the wrong shape (`occurrence` is a whole number
  from 1, and every other field a string), a route other than `product` and
  `narration`, or one call site twice.

## Character Tables

A second engine that runs no interpreter holds what Python's `str` and `re` make
of a code point as tables. `python -m parity tables` holds the tables of the
Rust engine to the interpreter of the oracle side at every code point, and
`python -m parity tables --write` writes them from it. It compares no two
engines.

- **Answers.** The tables are built from what the `points` command of the oracle
  side prints (Interpreters Run, Names): the interpreter's own answer for each
  of the 1,114,112 code points, the surrogates among them.
- **Tables.** A set holds every code point a property is true of. A mapping
  holds every code point a property changes, each with what the property changes
  it to, so a code point a mapping does not hold stands for itself. The table
  below names each table with its property.
- **Read as one.** Where the engine reads two properties as one, the command
  first holds the two against each other at every code point, and refuses the
  answers at the first code point they differ at: `isspace` and `\s`;
  `isdecimal`, `\d` and the code points with a `decimal`; and `isalnum` and
  `\w`, which also holds the underscore.
- **Surrogates.** A Rust `char` holds no surrogate. The command refuses answers
  under which a table holds a surrogate or maps to one, so no answer of the
  interpreter is left out of a table.
- **Two files.** `crates/wiki-pytext/src/unicode/tables.rs` is the Rust source
  the engine compiles, formatted as `cargo fmt` leaves it.
  `crates/wiki-pytext/tests/fixtures/unicode.txt` states the same tables for the
  engine's tests, which hold every lookup of the engine to it at every code
  point, and one table more, `NFC`, which the engine reads from a library. Both
  name the version of the interpreter's Unicode tables, as the oracle file
  states it.
- **The tests' file.** A line that opens with `#` is a comment, and `[NAME]`
  opens the table of that name; the tables stand in the order of the table
  below. A set lists its code points as ranges in ascending order, one
  `first..last` on a line, no two of which overlap or touch. Every other table
  lists each code point it holds on a line of its own, in ascending order,
  followed by what the code point maps to. Every number is in hexadecimal: a
  code point, or in `DECIMAL_VALUE` the digit a code point stands for.
- **Check.** The command reads the tests' file back, expands each table to the
  code points it states, and compares it with the answers at every code point. A
  table that differs is a finding that names the first such code point, and so
  is a file that states no table for a name, a table twice or a line that is no
  entry. Both files must then be the ones the answers render, byte for byte. The
  command exits 0 when there is no finding, 1 when there is one, and 2 on a side
  the oracle rules refuse and on answers it refuses.

| Table                 | Property                                         | Holds                                             |
| --------------------- | ------------------------------------------------ | ------------------------------------------------- |
| `WHITESPACE`          | `isspace`                                        | a set                                             |
| `LINE_BREAK`          | `splitlines`, as the end of a line               | a set                                             |
| `PRINTABLE`           | `isprintable`                                    | a set                                             |
| `ALPHA`               | `isalpha`                                        | a set                                             |
| `ALNUM`               | `isalnum`                                        | a set                                             |
| `DECIMAL`             | `isdecimal`                                      | a set                                             |
| `IDENTIFIER_START`    | `isidentifier`, as the start of an identifier    | a set                                             |
| `IDENTIFIER_CONTINUE` | `isidentifier`, as a later part of an identifier | a set                                             |
| `CASED`               | `title`, as a cased letter                       | a set                                             |
| `CASE_IGNORABLE`      | `lower`, as a code point it reads past           | a set                                             |
| `LOWER`               | `lower`                                          | a text for each code point                        |
| `CASEFOLD`            | `casefold`                                       | a text for each code point                        |
| `DECIMAL_VALUE`       | `decimal`                                        | a digit for each code point                       |
| `RE_LOWER`            | the lower case `re` compares by                  | a code point for each code point                  |
| `RE_UPPER`            | the upper case `re` compares by                  | a code point for each code point                  |
| `RE_CASES`            | the other code points `re` matches               | code points for each code point                   |
| `NFC`                 | the normal form NFC                              | a text for each code point; the tests' file alone |

## Function Differential

A second engine ports v1's functions one for one, and answers for one function
at a time through its probe. `python -m parity probe` puts each function the
probe answers for to the same arguments on both engines and reports every case
they answer differently. With `--engine` the reference side answers what is
expected and the engine's probe is held to it. With none, the reference side
under a second hash seed takes the engine's place, so a function whose answer
turns on something its arguments do not hold shows as a difference.

- **Probe.** The probe of a second engine is the command `_probe` of its own
  command line. It reads one request from each line of stdin and writes the
  answer to the same line of stdout, before it reads the next request. A request
  is a JSON object of `name`, the name of a function, and `args`, an object that
  gives every parameter of the function its argument by the parameter's name.
  `_probe --list` prints one object for each function instead, with its `name`
  and, as `rust`, the path of the function or of the static it reads. The object
  of a pattern (below) also holds its `flags`, its `operations` and, where the
  engine does not build the text for a key, its `pattern` text.

- **Answers.** `returned` with the value; `raised` with the type of the
  exception v1 raises and its `text`; `refused` with the engine's own message
  for input it does not run; or `invalid` with the reason the request is not one
  the function takes. A probe that ends before it has answered a request died on
  that request, which is a difference, and the requests after it are asked
  again. After twenty deaths on the cases of one function its other cases are
  not asked: the run counts them, and that is a finding (`unasked`). A run of a
  probe that takes an hour has hung: it is stopped, and the run of the harness
  fails with an error that names the side and the request it hung on, the first
  with no answer, and the files that keep that request and all of the run's,
  after a line that prints the seed. So a probe writes out each answer before it
  reads the next request.

- **Values.** An argument and a returned value have the JSON form of a recorded
  format call (Replay, Format Calls), so a value is spelled as Python holds it:
  a tuple, a set and a mapping as their marked objects, a position as a count of
  code points, and what v1 states as a sentinel as that sentinel. Two answers
  are one when their JSON texts are the same, with the keys of every object in
  order. Python calls `true` and `1` equal, `1` and `1.0`, and `-0.0` and `0.0`,
  and calls no NaN equal to itself; the texts hold each pair apart and spell
  every NaN alike. So an engine writes a float with a float's spelling (`1.0`
  for the float, `1` for the integer), and a float that is no number as Python's
  `json` does (`NaN`, `Infinity`, `-Infinity`).

- **Reference.** The reference side answers through
  `parity/plugins/parity_probe.py`, in its own interpreter and under a fixed
  hash seed. Behind a name stands the function of v1 that the format map gives
  the name to as `probe`, or one of the script's own functions, which state what
  Python itself does (`nfc`) or what a library v1 loads with does
  (`yaml_events`, the events and the error of PyYAML's C parser, as v1 loads it;
  `yaml_resolve`, the tag its resolver gives a `value` whose text states none;
  and `yaml_constructs`, the name of the class of the error its safe constructor
  raises on that value under that tag, or null where it builds one), or a writer
  of v1's checked (Writers, below). A function of v1 that takes the loader a
  block is composed with (`_nested_too_deep`) stands behind its name with that
  parameter given: the loader v1's reader of a block chooses, PyYAML's C loader,
  so the function is listed without the parameter and a request states the other
  arguments alone. A function of v1 that takes bytes (`refusal`) stands behind
  its name given the bytes of the list of integers a request states them as,
  which JSON holds. A function of v1 that writes the text of a regex
  (`translate`) stands behind its name as whether that regex matches a text a
  request adds (Globs, below). The script lists each name with its function and
  that function's parameters, binds a recorded call to the request that makes
  it, and cuts the frontmatter block from a file as v1 reads and splits it.

- **Patterns.** Python's `re` stands behind eight names of the reference side.
  `re_search`, `re_match`, `re_fullmatch`, `re_finditer`, `re_findall` and
  `re_split` take `pattern`, `flags` and `text`, `re_sub` takes `repl` after
  them, and `re_escape` takes `text` alone. `flags` holds the letters of the
  flags the pattern is compiled under, of `i`, `m`, `s` and `x`. A match is a
  list of two. The first lists the span of each group by its number, the whole
  match first: a pair of positions, or null for a group that took no part. The
  second lists each named group in the order of the pattern, as its name and its
  span. `re_search`, `re_match` and `re_fullmatch` return a match or null, and
  `re_finditer` a list of matches. `re_findall` and `re_split` return Python's
  lists as they are, so `re_findall` holds a tuple for each match of a pattern
  with two groups or more.

- **A pattern a user wrote.** `regex_verdict` takes `pattern`, `flags` and
  `texts`, a list of texts, and stands for the three places v1 takes such a
  pattern: `match`, which compiles it under `i` where `--ignore-case` asks and
  asks `search` of each line; `naming.pattern`, which compiles it under no flag
  and asks `fullmatch` of each page name; and the hint lines `match` prints,
  which v1 reads from the warnings of a compile under no flag. Its flags are
  drawn as `i` or none, the two v1 passes, since the hint lines are read under
  no flag. It returns a list of two: the hint lines, and for each text a list of
  three, or null where `re` does not compile the pattern. The three are whether
  the pattern finds the text, whether it finds it through the line filter an
  engine's `match` searches a line with, and whether it matches all of it. v1
  has no filter, so the reference side's second item is its first, and an engine
  whose filter changes a verdict, or whose two finds differ, shows. So the hints
  of a pattern `re` rejects are compared too, as far as its parse reached, and
  its error is not: the words are the library's. A number in the pattern longer
  than Python's `int` reads raises its `ValueError`, which v1 does not catch, so
  that error is the answer, and v1 meets it before any hint line, as its hints
  come first. A pattern nested past the interpreter's own stack raises that
  `RecursionError`, which no engine's hints can follow, so it is judged as a
  refusal is (below).

- **A pattern of v1.** An engine also answers for each pattern v1 hands to `re`,
  under the name the format map gives the text as `probe`. No function of v1
  stands behind such a name: the text does. The reference side runs it under
  `re` through `pattern_spans`, which takes `pattern`, `flags`, `text` and
  `operations` and returns what each of the operations finds, in their order: a
  match or none for `search`, `match` and `fullmatch`, and every match of
  `finditer`, each match as above. It runs no other operation. An engine lists a
  pattern with its `pattern` text and its `flags`, as letters in the order `i`,
  `m`, `s`, `x`, and both must be those of its row (`literal`). It also lists
  its `operations`, each once, which must be those of its row (`operations`),
  the ones v1 calls on the pattern. A request gives the `text`, and the answer
  is an object that holds what each listed operation finds, under the
  operation's name. Each that the row states is held to what `re` finds by it
  with the row's text under the row's flags, and the reference side is asked
  those of the row alone. An answer that does not hold exactly the listed
  operations is a difference and a finding (`operations`). A name the reference
  side lists as a function is that function first, as `regex_verdict` is.

- **A pattern built for a key.** Where the row states a template, the engine
  builds the text for each request. It lists the flags and the operations and no
  text. A request gives the `text`, the `key` and whatever else the engine
  builds the pattern from, as the pattern's row in `parity/inputs.py` states: a
  template with no row is `ungenerated`, and a row that does not name `text` is
  a `parameters` finding. The answer also holds the text the engine built, as
  `pattern`. The harness builds v1's text for the case from the template: each
  brace holds the piece of the format map that v1 puts there, itself built where
  it is a template, and the brace `spelled` holds the key as `re.escape` of the
  reference side spells it. A brace that names a local of v1's names the piece
  the local holds (`key_line`, the piece of `_key_pattern`), and two turn on the
  case: `opener` holds the piece of any key where the case gives no key and the
  piece of one key where it gives one, and `items` holds the arm of a sequence
  item where the case's `items` is true and nothing where it is false. The
  reference side runs v1's text under the row's flags, and the engine's text
  must be that text, with the piece its row rewrites (`rewrite`) put the row's
  way: an answer that states another, or none, is a difference and a finding
  (`template`). A template with a brace the harness puts no piece in is a
  `template` finding, and its pattern is put to no case.

- **Pattern cases.** A pattern is put to drawn cases and to given ones. Its
  `text` is a passage, one line or a text of several: written from the grammar
  of a text, or changed from a text the recorded calls hand to v1's format
  functions or, where the run reads the pools, from one of a sample of each
  pool. A passage alone seldom holds what a pattern looks for. So two in five of
  the texts of a pattern the row states whole also hold a text the pattern
  takes, put in the passage's place, at its start, at the start of one of its
  lines or anywhere: it comes from a walk of the pattern as `re` parses it, with
  one arm of each choice, a few rounds of each repeat, one character of each
  class and, for a reference, the text of its group. The walk reads past what a
  pattern looks at around a match, so one text in four is a run of the
  characters the pattern itself names, its literals and the ends of its ranges,
  with a space, a letter and a newline, and with the characters a scan of it
  likeliest takes for a blank or a line break: a tab, a carriage return, a
  vertical tab, a no-break space and an ideographic space. Such a run is where a
  lookaround turns a match into none. And half the cases that name a `key` hold
  a field of it: a drawn text takes a key line in one of the spellings of a
  block, with lines below it now and then, and a text of a corpus keeps its
  bytes and gives the case one of the keys it holds. A drawn key is one the
  known texts hold, one that holds a character a pattern gives a meaning to, a
  quote or nothing at all, or one past ASCII. A row of `parity/inputs.py` for a
  pattern takes the place of these kinds whole. The run counts the cases of each
  pattern in which `re` finds a match by a listed operation, and a pattern none
  of whose drawn cases holds one is a finding (`unmatched`): it was held to
  nothing.

- **Line grammar.** v1's line grammar of a block (`fold_lines` and the thirteen
  helpers of `_uncommented` to `_quote_close` in the format map) is put to the
  parts of a block it reads: a line, a value a quote opens and where in a value
  a quoted scalar opens, the key line of a field, the lines below it and the two
  together, and the lines of a whole block. A drawn line is a run of the pieces
  the grammar reads, so one line meets a quote where a value starts and inside
  one, a scalar left open, nested flow brackets and a comment after text, with
  anchors and tags. A double-quoted value may end in an escaped quote, and a
  drawn block now and then opens with no fence. A part of a corpus is cut from
  each block of the pool: its lines, the values on them a quote opens, and the
  fields that open at a column-0 line holding a colon, each running to the next.

- **Blocks.** v1's reading of a block through its strict loader
  (`_compose_block`, the three verdicts v1 reads from it, `_nested_too_deep` and
  `_continues_a_scalar`) is put to drawn blocks and to every block of a corpus.
  A composed block is v1's tuple of five: the kind, the fields as a mapping of
  each key to the tuple of its text, its style and its tag, or to null for a
  collection, the findings, each a tuple of its line, its reason and its cause,
  the key lines, each a tuple of its key and its line, and whether a node is
  aliased. A drawn block is a changed one, which takes a part of the grammar now
  and then, or fences around a body: a run of parts most often, and else a YAML
  text, a nest of collections, or a root that is no block mapping of plain keys.
  A part is a field, a group of fields or a line between two. Three runs of
  parts in five hold only parts a strict reader composes, so the block is
  composed whole and its findings are those of its keys: a key named twice, an
  alias for a key, a key that is no scalar, a merge key, two keys on one line of
  the file, a key named twice in a nested mapping. In the others one part in
  three is one the reader rejects, by itself or by what one line is to another.
  A part states an anchor no part before it states, and an alias names one of
  those. A nest opens 99 to 130 levels, either side of the deepest v1 reads
  below the root and below one level more, since v1 counts every collection its
  loader's parser opens, the root at level 0: flow brackets on one line, across
  lines or one to a line, the indicators of items and of explicit keys, and
  mappings by indentation alone; under a key, an item, an explicit key or value
  and a key that is quoted, holds a colon or is a flow collection; behind an
  anchor or a tag on its own line or the line above, which is the line v1 then
  names; after a second document starts; and across each character the parser
  alone breaks a line at. A nest is also drawn where v1 counts no level: inside
  a quoted scalar, a block scalar, a continued value and a comment, and behind a
  no-break space, which separates nothing. It is drawn behind a tag directive
  whose escapes spell no UTF-8, at the stream's start and after a document's
  end, where v1's loader fails to make the event that opens the document and v1
  counts on past it. And it is drawn behind what ends the parser's events before
  the bound or at it, where v1 leaves the block to its composer: a tag whose
  escapes spell no UTF-8, which v1's loader fails to make an event of before it
  counts the event, a tag on the collection at the bound or next to it and the
  root's through such a directive's handle among them, and a part the reader
  rejects. A nest of two halves often splits at the bound, so that what opens
  the second half, behind its anchor or its tag, is the collection at the bound
  or next to it. Now and then every level of a nest opens at column 0 of a line
  of its own, behind a byte order mark or two, since v1 reads each place a
  character early in a body such a mark opens and so names the line above. A few
  bodies end with lines of white space alone, where a finding past the end of
  the content names the last line that holds any. The fences are plain most
  often, and some blocks have none, one after a byte order mark, or a body a
  second mark opens. `_nested_too_deep` takes the body of a block: a drawn one,
  and the lines between the fences of each block of the pool.

- **Fields and repairs.** v1's span of a field (`_field_span`, and `field_text`
  and `field_line`, which read it), its key lines (`_key_at`) and the end of a
  block (`_block_end`) take a block, and the three that take a `key` are given
  one the block holds most often: what a line holds before its first colon,
  without node properties and quotes. The others are keys of the grammar of a
  block or keys drawn as a pattern's are. A span is v1's tuple of two positions,
  and the key lines are v1's mapping of each block line to its key. Half the
  drawn blocks of a reader of one field hold a field of the grammar of a line,
  behind node properties now and then, with a value, none or a comment alone on
  its key line, and items and comments below it, and one in five ends its
  document above the closing fence. `repair_breaks_frontmatter` takes `before`
  and `after` from a joint row. A block of a corpus is `before` with the `after`
  a planner passes: what v1's `repair_frontmatter` writes of it under the
  options a planner gives, with its stamp written again by `restamp_updated`. A
  drawn `before` takes such an `after` most often, under the planner's options
  or others, restamped or not; one in four of those is changed, by a quote that
  opens a value and swallows the key lines below it, closed some lines down or
  never, or in a few characters, and the rest are `before` itself or an
  unrelated block. One drawn `before` in five folds the lines below a quoted
  value of a key the tool owns into it, behind node properties now and then, an
  item, a key line or a comment at column 0 among them, and a comment shaped as
  a key after it; some hold a title or a category with no value, which a repair
  removes; and one in twenty is one no planner repairs, in which v1 may split
  the key line of such a field past its end and raise `IndexError`, which an
  engine answers as v1 raises it.

- **Readers of a field.** v1's readers of one field (`read_frontmatter_field`
  and the four readers of a named field, `_read_field_lines`, `_scalar_fields`,
  `_is_unset_field`, `is_collection_field`, `quoted_controls` and
  `comment_cuts_desc`), `line_keys` and `field_line_ranges` take a block, and
  those that take a `key` are given one as the span of a field is. Half the
  drawn blocks are drawn as a reader of one field meets them, as above; the
  others hold a few fields of the keys v1 reads, in the spellings each reader
  tells apart: escapes that decode to controls, to a carriage return or a NUL,
  or to text, comments that cut a plain value, the spellings that unset a field
  and those that are text, block scalars with their indicators, collections and
  values over lines. Some of those hold a part a strict reader rejects, so the
  line grammar reads the same fields, some open their body with two byte order
  marks, after which v1 names each key line a line early and raises `IndexError`
  reading a collection, which an engine answers as v1 raises it, and some end
  with a block scalar's header and no closing fence. `field_line_ranges` is
  given the lines of the file the block opens, a body's among them, with a line
  of the block now and then blanked or written otherwise, as a mask writes it,
  or cut short above the end of the block, where v1 raises `IndexError`; and its
  keys are none, `desc` alone, or a few keys drawn as the key of a span is.
  `field_value` is given a line of a block and what v1's caller knows of the key
  it opens: none, the empty text, or most often what the line holds before its
  first colon, without node properties and quotes. `join_lines` is given a text.

- **Writers.** v1's writers of a stamp (`restamp_updated`, `restamp` and
  `_fill_stamp`) take a block, and its writer of a new page's block
  (`build_frontmatter`) takes a name, two stamps and a description. Each stands
  behind a second name too, its own with `_checked` after it, for which the
  reference side's script puts v1's `repair_breaks_frontmatter` to what the
  writer writes: the answer is a list of the block written and whether it breaks
  the block the writer was given, or the empty block for a new page's, so a
  write that breaks a block shows in the verdict as well as in the text. The
  reference side lists the writer behind a second name as its `checks`, and a
  recorded call of a writer is a suite case of its second name too. A drawn
  block is drawn as a block is, and most take a field of a stamp or two, behind
  node properties now and then, with no value, comments alone, node properties
  over nothing, a stamp or a value over lines, and lines below it; one in ten
  ends such a key line with a carriage return, one in ten ends every line of the
  block with one, and one in twenty has such a key line in place of its closing
  fence. The key is a stamp's most often, else one the block holds, and the key
  a missing stamp goes before is most often the one v1 pairs it with: `updated`
  for `created`, and none for any other. A stamp is a clock's, one `strftime`
  writes in a drawn format at UTC or at an offset from it, the format holding a
  backslash now and then, or a value a plain scalar would misread, drawn as a
  scalar is. A name is words of a page or such a value, and a description the
  placeholder, one line, or lines a literal block scalar takes, whose first line
  of content opens with white space now and then and some of which hold a
  character that leaves them a double-quoted scalar. A corpus case gives each
  writer of a stamp every block of the pool, and the writer of a new page's
  block every description of a row of an index. Where the field of the key opens
  on the last line of a block with no closing fence, v1 splits its empty key
  line past its end and raises `IndexError`, which an engine answers as v1
  raises it.

- **Repairs.** v1's writers that repair a block (`strip_blank_lines`,
  `repair_frontmatter`, `order_frontmatter` and `seed_frontmatter_title`) take a
  block drawn as a block is, and each stands behind a second name with
  `_checked` after it, as a writer of a stamp does. `repair_frontmatter` takes a
  page name and a stamp drawn as those of a new page are, and its three options,
  each drawn either way and each set in a corpus case, as a planner sets them;
  `seed_frontmatter_title` takes a title, none most often, which seeds the
  placeholder, or `null`, words of a page or a value a plain scalar would
  misread. The repair stands behind a third name, `repaired`, which the
  reference side's script lists as checking it too, so an engine that answers
  for the repair answers for it, and a recorded call of the repair is a suite
  case of it. Its answer is the block repaired, whether
  `repair_breaks_frontmatter` holds of the block given and the block repaired
  and restamped with the call's `now`, which is the pair a planner checks, and
  the findings of the strict reader on the block given and on the block a write
  makes of the repaired one: restamped, ordered and rid of stray blank lines;
  and whether a planner repairs the block given: a block that is not empty, the
  whole block v1 cuts from its lines, neither valid YAML that is no mapping nor
  a mapping no writer can address. The driver also fails a run (`unloadable`) on
  a case of a block a planner repairs, under the planner's options, whose answer
  on the reference side says the repair breaks nothing (the second item is
  false), the block given has no finding and the block written has one, since a
  planner writes such a block: that is v1 breaking the guarantee that a block it
  writes stays one its reader accepts. Where the first line of the field of a
  key the repair edits holds no colon, v1 splits its key line past its end and
  raises `IndexError`, and an engine answers as v1 raises it. That happens where
  the field spans no line in a block with no closing fence, and in a closed
  block a planner repairs whose body opens with a line of three byte order marks
  or more: the repair strips one, the strict reader one more, and the mark left
  opens the body, so the reader names each key line at the line above it. The
  repair's check, put to a block whose body opens with two, and the restamp of
  the block repaired raise the same way. A drawn block of the repair can open
  its body with such a line.

- **Index and page.** v1's rows of an index (`match_link_row` to `escape_desc`
  in the format map) and its split of a page (`extract_frontmatter`,
  `parse_page`, `body_words` and `render_page`) are put to the text of an index
  and of a page and to the parts of an index they read. A drawn index opens with
  a frontmatter block, closed or left open, behind fences with and without white
  space and byte order marks, then a heading and prose, and goes on with rows:
  with a description and with none, a category before a label, escaped as a
  formatter escapes them, with white space and the unit separator around them,
  rows out of form, and lines that go on with a description, a line that opens
  with a thematic break and goes on among them, with blank lines between them. A
  delimiter, what a formatter leaves in its place or none ends the rows, and
  user content follows. A drawn page is an index, or a block and a text that may
  hold a line that only looks like a fence, and a page of a corpus is an index
  of the pool, or any page with `--pages` (Corpus cases). A part of a corpus is
  cut from each index: its lines, all of them as the lines of a file, the lines
  below its block and its heading, the description of each row with the lines
  that go on with it, and its rows as a writer is given them. The delimiter a
  reader or a writer is given is most often v1's `***`, and now and then
  another, which a port that holds none of its own reads alike. A corpus case
  gives each the delimiter v1's callers give, `***`, so every part of the pool
  is read as the tool reads it. v1's flag `repair` is set in every case, as
  every caller of v1 sets it, and an engine may take the flag cleared as a
  request it does not take.

- **Markdown.** v1's masks and first heading (the four functions of
  `wiki.util.markdown`), its `replace_heading` and the scans `lint` runs over
  the lines of a page (`parse_regions` to `control_characters` in the format
  map) are put to the text of a page. A drawn page is a known one with lines put
  in, or lines of Markdown: fences of backticks and of tildes, of several
  lengths, indented, too far indented, with text after them, and lines that
  close one or only look as if they do; headings, inside a fence and out; code
  spans of one to three backticks, closed, left open and across lines; comments,
  closed, left open and across lines; directives of a region, well and badly
  formed, and well-formed regions put around some lines, which may nest or
  overlap, a start nested in one followed by a well-formed region of its
  directive, and starts left open after a later start of another directive; list
  items, nested and out of form; indented code, by spaces and by tabs, after a
  list item and after prose; escaped wikilinks; lines a hyphen ends, with the
  words of a suspended hyphen after some; and control characters. A page of a
  corpus is an index of the pool, or any page with `--pages` (Corpus cases).
  `wrapped_marker_lines` also takes the raw text a page was masked from, drawn
  beside it: its lines, some with a code span before them or in place of a blank
  line, and now and then one line short, where v1 reads past the end of the raw
  lines and raises `IndexError`. A corpus case gives each scan and
  `mask_comments` what v1's `mask_code` makes of the page, and
  `mask_indented_code` what v1's `mask_comments` then makes of that, as `lint`
  chains the masks, each asked of the reference side as the case is drawn; it
  gives `wrapped_marker_lines` the page itself as the raw text, so every page of
  the pool reaches each scan in the form `lint` gives it. A set of lines is
  answered in its marked form, its members in the order of their JSON text, and
  the regions as v1's mapping of each directive, in the order its first region
  closes, to the tuples of the first and the last line of its regions.

- **Text.** Python's `str` stands behind fourteen names. `str_strip`,
  `str_lstrip` and `str_rstrip` take `text` and `chars`, the characters to strip
  or null for white space. `str_split`, `str_splitlines`, `str_lower`,
  `str_casefold`, `str_isalpha`, `str_isalnum`, `str_isidentifier`,
  `str_isprintable` and `str_len` take `text`; `str_expandtabs` takes `text` and
  `tabsize`; and `str_slice` takes `text`, `start` and `stop` and returns
  `text[start:stop]`. `textwrap_dedent` takes `text`, and `py_repr` returns the
  `repr` of its `text`.

- **Bytes and the operating system.** A request gives bytes as a list of
  integers, one for each byte. `read_text` returns what a read of `data` in text
  mode returns, as v1 reads a file: decoded as UTF-8, with each line end written
  as `\n`; bytes that do not decode raise the codec's `UnicodeDecodeError`,
  whose text is compared. `decode_replace` returns `data` decoded with each
  sequence that does not decode replaced. `os_strerror` returns the message for
  the error number `errno`, and `os_error` the text of an `OSError` of `errno`
  for a call that names `filename`. The message is the C library's of the host,
  so on each host the engine is held to the interpreter there, and a host of
  another C library has other messages.

- **Floats.** A request gives a double as the text Python's `float.hex` writes
  (`0x1.8000000000000p+1`, `-0x0.0p+0`, `inf`, `nan`), so every double reaches
  both sides exactly, its NaN, infinities and negative zero among them.
  `float_repr` returns the `repr` of `value`, and `float_format_1f` the text
  `.1f` writes for it. v1's `format_words` takes `count`, a word count of 64
  bits.

- **JSON.** v1's `strict_loads` takes `text` and returns the value it reads, an
  object as a marked mapping, or raises: a `ValueError` in v1's words for what
  it refuses, or the `JSONDecodeError` of `json.loads` for a syntax error. Two
  names stand for `json` itself: `json_repr` returns the `repr` of what
  `json.loads` reads from `text`, and `json_dumps` the text `json.dumps` writes
  for it under `indent`, a count or null, `sort_keys` and `ensure_ascii`. An
  integer past 64 bits is spelled whole in an answer, as Python's `json` spells
  it. A text for `json.loads` is drawn so that it reads into no string with a
  lone surrogate, which Python holds and an engine's text does not; v1's strict
  reader refuses one, and its texts draw them.

- **Timestamps.** Python's `datetime` stands behind three names, for the
  directives v1 takes in a timestamp format (`%Y`, `%m`, `%d`, `%H`, `%M`, `%S`,
  `%z` and `%%`). `strftime` takes `format`, `instant`, in seconds since the
  epoch, and `zone`, the key of a `timestamp.timezone` or null for UTC, and
  returns what `datetime.fromtimestamp(instant, zone).strftime(format)` writes
  in the zone v1's settings give the key (`_timestamp_zone`), which judges the
  zone file before `zoneinfo` reads it. `strptime` takes `data_string` and
  `format` and returns what `datetime.strptime` reads: the year, the month, the
  day, the hour, the minute and the second, the offset from UTC in microseconds
  or null, and the text `strftime` writes it in again. `strptime_pattern` takes
  `format` and returns the pattern `strptime` reads a text of it by. v1 reads
  these failures alike, so each answers null where Python raises: a key v1 knows
  no zone of, which is one `zoneinfo` refuses or finds no file for, a folder and
  a name too long for a file among them; an instant outside the years `datetime`
  holds; a text that does not read; and a format that names a directive twice. A
  zone file v1 finds it cannot use is another failure: v1 raises a settings
  error that names the key and the reason, and `strftime` answers it as that
  `ValueError` with the reason alone as its text, the words between the
  parentheses of v1's line (`it is cut short`, or
  `it cannot be read: Permission denied` for a file that does not read). An
  engine answers the same error with the same reason, or it differs. An engine
  finds a zone on the folders `PYTHONTZPATH` names, or where it is not set on
  those the interpreter is built with, as `zoneinfo` does. A run sets it for
  both sides, to its zone folder (Zone Files, below) and then the folders the
  reference side's interpreter is built with, so both sides read one file for a
  key; a key no folder holds a file of is a refusal, which the judge excuses
  where it finds no such file either. The first 1,000 drawn cases of `strftime`
  that name no drawn zone file are asked again of two probes where the variable
  is not set, as cases of the source `unset`, so an engine's own search path is
  held to the folders the interpreter is built with, as a user who does not set
  the variable meets it. Then each key of `parity/zones.txt` is asked in turn,
  with the other arguments drawn, of two probes where the variable names the
  folder of zone files of the `tzdata` package the reference side's interpreter
  imports, and the judge searches that folder: these are cases of the source
  `tzdata`, as many as the run draws, up to 10,000, and at least one a key. The
  package holds slim files, whose transitions end where the rule of the footer
  takes over, where a host's zone files may list each transition to 2037, so a
  reader that misses the rule before 2038 shows there. An engine may also refuse
  a format whose pattern is past its regex engine's size limit. The judge
  excuses no such refusal: no drawn format is such.

- **Zone judge.** v1's judge of a zone file stands behind `refusal`, which takes
  `data`, the bytes of a file, and returns the reason the file cannot write
  stamps, or null where it can (`wiki.core._tzif.refusal`). The judge refuses
  data `zoneinfo` finds no TZif data in, data a strict reader of RFC 8536
  refuses, an offset Python's `datetime` does not hold, and data `zoneinfo`
  reads otherwise than the RFC, each with a reason of its own, and where data
  has several faults the reason is that of the check v1 runs first. So an engine
  is held to v1's checks in v1's order. Two in five of the drawn data are a
  drawn zone file whole (Zone Files, below), in a class of fault or in none.
  Three in twenty stand past the margins of two checks v1 runs one after the
  other, each file one of thirteen pairs: a rule a day from UTC that disagrees
  with the last transition; such a rule that names a zero-based day; a rule of
  `J59` and a zero-based day, either first; a rule of daylight time a day from
  standard time with `J59` or a zero-based day, or with dates at a margin;
  transitions out of order under a rule at that margin; transitions out of order
  past 9599-12-30T22:00:00Z; a first transition at the 64-bit bound with a last
  one past that instant, or with a first type of daylight time; a first type of
  daylight time with a transition that sets the clock back; two set back in a
  row, the second past the first; and a daylight type a day from standard time
  with a later transition that sets the clock back, or with a last transition
  four days or less before the rule's first change. Most of the rest is a drawn
  zone file with one to three faults more: a byte changed, cut out or put in, a
  count of either header set to a small number or to one either side of what a
  signed 32-bit number holds, or the data cut short at any byte. A few are no
  TZif data: the start of a header's magic, or text. v1 has one reason that
  turns on its interpreter: a last transition to a daylight type that `zoneinfo`
  looks past the transitions for, which it refuses under the Python releases
  without the bound check and reads under the others. The oracle side's
  interpreter reads such a file, so `refusal` answers null for it there and the
  drawn files that hold one are compared as files v1 reads.

- **Zone files.** Four keys in ten of `strftime` name a drawn zone file
  (`parity/tzif.py`): TZif data written from a number, of version 1 or later,
  with both headers, transitions, local time types, leap second records,
  indicators and a footer. The footer holds no rule; a rule of standard time
  alone or of daylight time between two dates of mid-year, which the last
  transition's type agrees with, or now and then does not; or a rule of the
  whole grammar an engine reads, with offsets to 24 hours, every form of date, a
  zero-based day and `J59` among them, and times to a week either way. Now and
  then a part stands a second either side of a margin at which v1 refuses the
  file, or at which a reader of TZif data with wider limits would, such as a
  type 26 hours from UTC; and one file in twenty is cut short or has a byte
  changed. Where `zoneinfo` misreads a file only some way past a margin, the far
  side is drawn there: a last transition up to 26 hours past the 400-year bound,
  to another offset than the type before it; a first transition at the least
  instants 64 bits hold, to a type an hour or two ahead of the next
  transition's; two transitions out of order whose offsets keep the wall-clock
  times in order, so the file is in `descending` alone; and dates of a rule four
  days apart from a time past midnight. A file of no transition and no rule now
  and then has two or three types of other offsets, of which `zoneinfo` reads
  the last and RFC 8536 the first; an engine follows `zoneinfo` there. The key
  `Drawn/<classes>/<number>` names the file whole: the run writes it from the
  number below its zone folder before the case is asked, and the classes are
  those of the table below that the file is in, joined by `+`, or `clean`. A key
  whose classes are not its file's names no drawn file. A class says what the
  draw aimed at, by the rules of the table; whether v1 refuses the file, and for
  which reason, is v1's to say, and no class excuses an answer. Each case that
  names a drawn file is counted under the classes of the file, with whether v1
  refuses it, and the run prints how many cases each class holds. An instant
  drawn beside a drawn file lies, four times in five, around one of its
  transitions or a change of its rule, at the edges of `datetime`, or at the
  epoch; or where `zoneinfo` misreads the file past a margin: past the last
  instant the engine reaches, before the transition after a first one near the
  64-bit bound, in the hours of a year's start in which the local year and the
  year in UTC differ for a rule whose dates come near an end of the year or each
  other, and the day after a change of a leap year for a rule of `J58` to `J60`.
  A test puts a file of each class `zoneinfo` reads otherwise to the reference
  interpreter's `zoneinfo` at those instants, and holds it to misread one of
  them, so a reader that takes a class as RFC 8536 does differs from `zoneinfo`
  there; a clean file it holds to misread none. A `descending` file has no
  reading by RFC 8536 for that test to hold it to; v1 refuses it, and an engine
  is held to v1's reason.

  | Class              | The file                                                                                        |
  | ------------------ | ----------------------------------------------------------------------------------------------- |
  | `version-one`      | Its first header is of version 1 by the digit `1`.                                              |
  | `version-below`    | Its second header is of a version below 2, over a footer that holds a rule.                     |
  | `daylight-first`   | Its first type is daylight time, and a later one that is not has another offset.                |
  | `set-back`         | A transition sets the clock back by more than the time since the one before it.                 |
  | `set-backs`        | Two transitions in a row set it back, and the local times the first repeats reach the second's. |
  | `daylight-day`     | A daylight type is a day or more from standard time, by the transitions around it.              |
  | `descending`       | A transition is at an instant below the one before it.                                          |
  | `late`             | A transition comes after 9599-12-30T22:00:00Z.                                                  |
  | `early`            | Its first transition comes more than `i64::MAX` seconds before the last second of 9999.         |
  | `rule-day`         | A date of its rule is a zero-based day.                                                         |
  | `rule-j59`         | A date of its rule is `J59`.                                                                    |
  | `rule-apart`       | Its rule has daylight time a day or more from standard time.                                    |
  | `rule-margin`      | The dates of its rule come within three days of each other or of an end of the year.            |
  | `rule-near`        | Its rule first changes the clock within four days of its last transition.                       |
  | `rule-unread`      | Its rule spells an offset of 25 hours or more.                                                  |
  | `offset-26h`       | A type is 26 hours or more from UTC.                                                            |
  | `footer-disagrees` | Its rule gives another type than its last transition at that instant.                           |
  | `offset-day`       | A type or its rule is a day or more from UTC, which `datetime` does not hold.                   |
  | `damaged`          | Bytes are cut from its end or changed.                                                          |

- **Diffs.** Python's `difflib` stands behind `unified_diff`, which takes `a`
  and `b`, two lists of lines, and returns the lines
  `difflib.unified_diff(a, b, lineterm='')` writes, the two header lines that v1
  drops among them. The lines repeat, so that a sequence of 200 lines or more
  leaves its popular lines out of the matcher's index, under each limit of a
  popular line its length gives from 200 to 400 lines, and the second sequence
  is most often a changed copy of the first.

- **Paths.** Python's paths stand behind eight names. `os_path_normpath` takes
  `path` and returns what `os.path.normpath` writes. `os_path_relpath` takes
  `path` and `start`, two absolute paths, as every path v1 hands it is, and
  returns the path `os.path.relpath` gives from `start` to `path`; an engine
  need not take a relative one, which Python reads from the working folder.
  `pathlib_parse` takes `path` and returns what `pathlib` makes of it: its text,
  its parts, its name, stem and suffix, its parent, its parents and whether it
  is absolute. `pathlib_joinpath` takes `path` and `other` and returns the text
  of `other` read from `path` with `/`; `pathlib_relative_to` takes `path` and
  `other` and returns whether `path` is relative to `other` and the text of
  `path` read from it; `pathlib_with_name` and `pathlib_with_suffix` take `path`
  and `name` or `suffix` and return the text of the path so changed. Where
  `pathlib` raises a `ValueError`, each answers null: v1 reads none of those
  messages. `os_path_realpath` takes `tree`, a list of entries each of which is
  `dir` or `file` and its path, or `link`, its path and its target, and `path`.
  Each side builds the tree in a new folder of the folder for temporary files,
  reads `path` below it, and returns what `os.path.realpath` and `Path.resolve`
  give, with `<root>` for the resolved folder, then removes the folder; a target
  that opens with `/` is read below the folder. The driver gives every side of a
  run one folder for temporary files, its own, as `TMPDIR`, so a path that
  climbs out of its tree reaches the same folders on each side. What a path
  resolves to depends on the host's file system, which may fold case and normal
  forms, so on each host the engine is held to the interpreter there.

- **Globs.** v1's globs of a wiki's exclude patterns stand behind three names.
  An engine builds a glob as it likes, so no text of a regex is compared:
  `translate` takes `pattern`, a glob, and `path`, and returns whether the regex
  v1's `translate` writes for the glob matches the path, as `re.match` finds it,
  which is how v1 matches a path with it. `literal` takes `pattern` and returns
  v1's tuple of the text of a glob that holds no wildcard and whether it floats,
  or null. `exclusion_verdict` takes `patterns`, a wiki's exclude patterns in
  their order, and `paths`, paths relative to the wiki's root as a walk spells
  them, and returns for each path the pattern v1's `_excluded_by` names, or
  null: v1's lookups by text and its test of the path and each ancestor run on
  the patterns as v1 compiles them, with no check of their form, which the
  settings check makes before. A path that is no path a walk spells, with an
  empty part or a `.` part, is a `ValueError`. A drawn glob holds segments,
  `**`, wildcards, classes with `!`, a `]` first, ranges in order and reversed,
  set operators and a `/`, a `[` with no `]`, the `[^` form v1 refuses, escapes,
  names `re` reads as syntax, and white space at either end. A path drawn beside
  a glob most often fills it: a few characters for each wildcard, a character a
  class names and folders for a `**`, below folders where the glob floats; it
  may also hold a newline, which `.` does not match, and, for `translate`, open
  or end with a separator. A drawn list of patterns holds globs, globs with no
  wildcard, now and then one listed twice, or some of the patterns a corpus
  lists, and its paths fill them or are paths a corpus holds.

- **Notices.** v1's events stand behind `notice`, which takes `kind`, the name
  `lint --json` gives a kind of notice, and `fields`, a mapping of the event's
  fields, and returns a tuple of the event's description, the note `lint --json`
  writes for it and the name of the level v1 logs it at: the default of the
  kind's hook, or the event's own where it has no hook, as the resolver's notice
  has none. The reference side makes the event of the kind's class with the
  fields and writes its note with v1's own writer of the document. A kind is
  drawn from all of v1's, and its fields beside it, in the order of the event: a
  text of any characters; a count that is small, at an edge that v1's line tests
  or names, or as large as 64 bits hold; an optional text left out, `None`,
  empty or set; and the reason of a malformed frontmatter left out, which gives
  v1's default, or set.

- **Settings.** v1's check of a wiki's settings stands behind two names, each of
  which takes `data`, the bytes of a settings file as a list of integers. Each
  side writes the bytes as the settings file of a wiki of its own, in a new
  folder of the folder for temporary files, and removes it once read. `settings`
  returns v1's warnings, each its key and its reason, and each policy as v1
  holds it, once v1 has checked every block as a command that reads policy does
  (`_validate_settings`, then `_warn_settings`): the naming policy's rules,
  allowed and denied characters, pattern text, lengths, flag and reserved names,
  each set sorted; the timestamp format and the key of its zone, null for UTC;
  the map policy's desc limit, indent and ellipsis; the titles and lint flags;
  the exclude patterns; and each link folder with the folder it names, `<root>`
  for the wiki's resolved root. `name_violation` also takes `names`, and returns
  the rule v1's `_name_violation` says each name breaks, or null. A check that
  fails is v1's `ValueError` with its text. An engine may refuse a file whose
  naming pattern or zone the judge calls outside the supported set
  (`kind: settings`), and refuses a format whose pattern its regex engine does
  not compile, which no drawn format reaches. A drawn file is now and then one
  the reader refuses: a byte order mark, bytes that are not UTF-8, JSON that is
  no object or broken, and each refusal of the strict reader. Otherwise it holds
  up to three blocks in any order, now and then a block that is no object, each
  with some of its keys in any order, a value now and then of the wrong kind
  (any JSON value, among them values the error cuts at 80 characters), and now
  and then a key no block reads or one that names no block. Its patterns are the
  naming tests' and drawn ones, its formats drawn ones and ones each rule of a
  format refuses, its zones keys of the database and odd keys, among them files
  of the database that hold no zone, its exclude patterns drawn globs and ones
  the check refuses or warns of, and its link folders climb up to 14 folders,
  past the filesystem's root from a folder for temporary files, or are ones the
  check refuses. The file of `name_violation` most often holds a naming block
  alone, and its names are v1's tests', ones each rule refuses and drawn page
  names, cut to the length a pattern's subject is where the file holds a
  pattern.

- **Walk.** v1's walk of a wiki's tree stands behind `walk`, which takes `root`,
  the absolute path of a wiki's root on disk, which both sides are given alike,
  and `scope`, the folder below it a walk starts from, empty for the root. It
  returns a list of four: each folder v1's `_walk` reaches, in its order, as its
  path, whether it holds its index, its folders and its files, as
  `_find_entries` lists them; each entry of those folders that v1 takes out, as
  its path, its cause and the pattern that names it or null, the cause the first
  test of v1's that holds (`index`, `dot`, `link`, `pattern`, `gitignore`); the
  paths `_gitignore_fence` holds, in the order of their bytes; and the kind of
  each notice v1 emits, in its order. A path is relative to the root, as v1's
  walk spells it, and one that is no UTF-8 is the list of its bytes. A walk
  reads a tree and runs git, so `walk` is put to the cases of its pool alone
  (`UNDRAWN` of `parity/inputs.py`): `roots`, which every run that compares it
  fills with the fixture families the file system holds (Fixture Families) and
  with the probe's own trees (the Names paragraph names the second): a folder
  whose index is spelled `_Index.md`, which a file system that folds case reads
  as its index (v1's commands on it differ under two hash seeds there, so it is
  no family), each root beside each folder of it, the folders below a link out
  of the root where a tree has one, and a folder that is not there, and with
  `--corpora` with each corpus's snapshot, its root beside each folder of the
  first level. Those trees are removed when the run ends. An engine refuses a
  tree that holds a name it would manage that is no UTF-8 (D4), which no tree of
  the pool holds. `page_text` takes `data`, bytes, which each side writes as a
  page below a wiki's root of its own, and returns the page's text as v1's
  `_current_text` reads it and whether its bytes hold a carriage return
  (`_has_crlf`), or v1's `PageDecodeError` with its text.

- **Floor.** `floor` is the bare cost every command but `read` pays: the walk,
  and a read and a split of each file a search reads. It takes `root` and
  `scope` as `walk` does, and is put to the same pool alone. v1's `_find_dirs`,
  `_search_files`, `_read_text` and `parse_page` stand behind it, and it returns
  a list of five: how many folders the walk reaches, how many files a search
  reads there (each folder's index and its pages), how many of those open with a
  frontmatter block, how many cannot be read as text (bytes that are no UTF-8,
  or a file gone), and the kind of each notice v1 emits, in its order. A walk
  that fails is answered as `walk` answers it. The engine's `floor` entry reads
  the settings file and the exclude block before it walks, where v1 reads the
  block at the first entry that reaches its pattern test: a folder or a regular
  file whose name opens with no dot, that is no symlink and, for a file, is no
  `_index.md`. So the two differ on a root whose settings fail where v1 judges
  no such entry: a root that holds none (only `.wiki` and `_index.md`, as `init`
  leaves it), a scope that is not there, a root that is a file. The pool holds
  no such case, and a root whose settings fail is compared only where v1 judges
  an entry.

- **Names.** v1's resolution of a typed name stands behind four functions, each
  of which takes `root`, a wiki's root on disk from the pool `roots`, and a
  second argument drawn beside it from the tree on disk below that root, which
  the draw lists once, links unfollowed and git's own folder left out.
  `resolve_path` takes `name`, a name `read` is given, and returns the file
  `_resolve_path` resolves it to, relative to the root as `_relpath` spells it,
  and the kind of each notice v1 emits; `resolve_folder` takes `name`, a scope,
  and returns the folder `_resolve_folder` resolves it to, the text of the error
  `_refuse_enclosing_wiki` then raises for it or null, and the notices' kinds.
  Either fails with v1's `FileNotFoundError` or `ValueError` and its text. A
  drawn `name` is most often an entry of the tree, a link and one a dot, a
  pattern or the fence takes out among them, changed up to twice as a user types
  one: another case, the decomposed form, a `/` at its end, `./` before it, a
  `..` part, `.md` added or taken off, its last name alone, the root's folder
  name before it, a missing name, or the root's path before it; the rest name no
  entry. `path_to_name` takes `path`, an entry as a walk spells it or the root,
  and returns `_path_to_name`, `_link_target` and `_links_by_stem` of it, the
  last two null for the root; `target_page` takes `target`, most often an entry
  with `.md` taken off, as a row spells a page, and returns the page
  `_target_page` finds, with `<root>` for the root, or null. Each case builds a
  wiki and may walk its tree and run git, so a run draws at most `DRAWN_ON_DISK`
  of `parity/inputs.py` of each, and takes each root of its pool once besides.
  The probe's second tree of its own holds the names these resolve among: pages
  whose names hold a dot, a page beside a folder of its stem, one leaf in two
  folders, links of a page's stem to a folder, to a file and to nothing, a
  folder an exclude pattern takes out, one that opens with a dot, and a wiki
  declared below the root. The answers follow the file system's rules of case
  and normal form, so a run on macOS and one on Linux each hold the engine to v1
  on their own host.

- **Link folders.** v1's reading of the folders outside a wiki its links may
  reach, `links.external`, stands behind four functions, each of which takes
  `root`, a wiki's root on disk from the pool `roots`. `link_folders` returns
  the text of the error `_refuse_aliased_link_folders` raises for a folder an
  alias leads back into the wiki, or null, and each entry
  `_warn_missing_link_folders` notes as absent, as written; it fails with v1's
  `ValueError` where the links block fails its check, and takes the roots of its
  pool alone. `external_target` takes `target`, the text of a link, which it
  joins onto the root as `lint` does, and returns the folder `_external_folder`
  finds, spelled from the root; for a target outside the root that no folder
  holds, the entry `_outside_entry` names; the spelling `_external_spelling`
  gives; for a target under a folder on this machine, the index
  `_external_index_target` names; each null where v1 has none; and the kind of
  each notice, read from the wiki's funnel, which a wiki it judges shares. A
  wiki the target needs whose settings fail raises v1's `ValueError`.
  `skip_cause` takes `target`, a row's target as `link_target` draws it, and
  returns the first cause v1 asks in turn, `link` (`_is_symlink_skipped`),
  `pattern` with its pattern (`_target_excluded_by`) or `gitignore`
  (`_target_gitignored`), or null, and the notices' kinds.
  `canonical_link_target` takes `path`, a page as a walk spells it, and
  `target`, and returns `_root_relative_form` of the target read from the root,
  where it lands inside, `_canonical_link_target` of it read from the page's
  folder, and the notices' kinds. A drawn `target` names a folder the root's
  settings list, or an entry below one, through the `..` the setting writes,
  about half the time; else a folder no setting names, beside the root or above
  it, or an entry below the root, through `./` or the root's own folder now and
  then; and then may lose or gain `.md`, end in `/`, be spelled from the file
  system's root, or change as a typed name does. Each draws at most
  `DRAWN_ON_DISK` cases. The fixture family `links` and the probe's third tree
  of its own hold their folders: the tree's settings name the probe's second
  tree, which declares a wiki with an exclude pattern, a folder that is absent,
  and a link beside the root that leads back into it, the one path of the
  probe's trees that climbs out of a root.

- **Page plan.** v1's plan of a page stands behind `plan_page`, which takes
  `text`, the text of a page; `path`, where the page is below a wiki's root;
  `instant`, an instant `WIKI_FREEZE_TIME` may pin, in seconds since the epoch;
  `format` and `zone`, the timestamp policy, as `strftime` takes them; and
  `titles_required`. Each side writes an empty file at `path` below a wiki's
  root of its own, which it removes once the page is planned, so v1's
  `_path_to_name` finds a file there, and gives the wiki the two policies as its
  settings would. v1's `_utc_now` writes the stamp under the pinned instant, and
  `_plan_page` plans the page from `text` under it. It returns the stamp, the
  planned text, each notice as its kind and its line, and what an index reads of
  the planned block: its category and its desc as a write leaves the block, and
  its desc as it stands, each a list of `returned` and the value or of `raised`,
  `IndexError` and its text. A plan that meets a key line with no colon fails
  with v1's `IndexError`. `text` takes every block of the corpora as a page, and
  every page where the run reads them (`--pages`); a drawn one is a known page
  changed, a block a repair meets above a body, a page drawn as a page is, or a
  body with no block, which byte order marks or an unclosed fence may open.
  `path` is `page.md` in a corpus case, and a drawn one holds names a normal
  form, a case, a dot or markup tells apart below up to two folders, the last
  most often with `.md`. `zone` is UTC most often, and the database's `UTC` in a
  corpus case, so every page of a corpus is planned. A key no zone file is found
  for, or a file v1 refuses, is answered as `strftime` answers it. v1's scans of
  a page for merge conflict markers and for the merge driver's hint stand behind
  three names, each of which takes `text`, every index of the corpora or every
  page where the run reads them, or a page drawn as the masks read one with the
  lines of a conflict, git's markers in their sizes, the hint line and lines
  only shaped like one put anywhere among its lines. `conflict_marker_lines`
  returns the lines `_conflict_marker_lines` finds, `merge_hint_lines` those
  `_merge_hint_lines` finds, and `conflicted` whether `_refuse_conflicted`
  refuses a plan of one page that holds the text.

- **Plan.** v1's plan of a run stands behind `plan`, which takes `root`, a
  wiki's root on disk from the pool `plan roots`, beside `scope`, a folder a
  walk starts from, as `walk` takes them, and `instant`, an instant
  `WIKI_FREEZE_TIME` may pin, in seconds since the epoch. Each side checks the
  wiki's settings first, as `update` does before it plans, and v1's `_utc_now`
  writes the stamp under the pinned instant and the wiki's own timestamp policy.
  v1's `_plan` then walks the scope and plans it. It returns the stamp; each
  file of the overlay, in its order, as its path below the root and its planned
  text, or null where that is the text read; each notice of the plan as its kind
  and its line; and the kind of each notice v1 emits as it walks and plans, in
  its order. A failure of the settings, the walk or the plan is v1's exception
  with its text. A plan reads a tree and may run git, so `plan` is put to the
  cases of its pool alone (`UNDRAWN`).

- **Stamps.** v1's readers of the stamps a block holds stand behind four names,
  each of which takes `format` and `zone` as a timestamp policy, but
  `updated_stamp`, which takes `text`, a page as `plan_page` takes one, and
  returns the `updated` stamp `_updated_stamp` reads of it. `stamp_instant`
  takes `stamp`, drawn beside the format as `strptime`'s, and returns the moment
  `_stamp_instant` reads of it: its date and time of day, its offset and its
  instant in microseconds, and whether its zone is the policy's, which Python
  compares by date and time of day; or null where the stamp does not read.
  `settle_stamps` takes `base`, `ours` and `theirs`, the three sides of a merge
  of a page, and returns the two sides `_settle_stamps` restamps. A side's block
  most often holds a `created` and an `updated` stamp, each written in the
  format of one of a few instants an hour or a day apart at an offset, so sides
  tie now and then, or drawn as a stamp in the format is; now and then quoted,
  valueless or missing, and now and then a side has no block. A policy's format
  names no directive twice, as the settings check refuses such a format, and its
  zone is drawn as `plan_page`'s or, for `stamp_instant`, as `strftime`'s.
  `last_write_stamped` takes `stamp`, a file's `updated` stamp, and `seconds`
  and `nanoseconds`, the time of the file's last write since the epoch, and
  returns whether `_edited_since_stamp` counts that write as the one that
  stamped the file: the reference side sets the time on a scratch file and runs
  the check's own lines on its `st_mtime`, and either side returns null where
  the time, or the stamp's moment with the grace after it, falls outside the
  years `datetime` holds, where v1 raises. The stamp is most often one of the
  instants of a merge's sides written at an offset, and the write falls near
  that instant, at it, within the grace, past it, or an hour or a day away, now
  and then moved by the offset, or is drawn beside the zone as an instant is,
  inside the years a file system holds; its nanoseconds are most often ones a
  read to the microsecond rounds at an edge.

- **Write.** v1's writer of a plan, run on one file, stands behind `apply_plan`,
  which takes `baseline`, the text the plan read of the file or null for none;
  `planned`, the text the plan would write; `disk`, the text the file holds when
  the writer comes to it, or null for no file; and `now`, the stamp of a write.
  Each side writes `disk` as the bytes of `page.md` at a wiki's root of its own,
  carriage returns and all, which it removes once the file is written, and hands
  the writer that one file: v1's `_apply_plan` with the file alone in its
  overlay and its baseline, and the engine's write of one file, whose plan hands
  it only a file it changes (D8). It returns the text the file then holds, or
  null; whether it was written; each notice as its kind and its line; the file's
  permission bits, or null; and how many names its folder holds beside it, a
  temporary file a write left among them. A restamp that meets a key line with
  no colon fails with v1's `IndexError`. The row draws a case whole. `planned`
  takes every block of the corpora, and every page where the run reads them,
  with `baseline` and `disk` the text itself with its first line that opens with
  `updated:` cut to the key, so each that holds such a line is written and
  stamped, and any other is left as it is. A drawn case most often draws
  `baseline` as a page `plan_page` takes, and `planned` as v1's `plan_page`
  plans it, which the reference side is asked for; else `planned` is drawn so,
  or now and then as a page whose `updated` value is an alias of an anchor above
  it or a quote or a bracket left open over a blank line, which the stamp drops
  before the block is put in order and its blank lines stripped, and `baseline`
  is a changed copy of it, the text itself or null. Neither holds a carriage
  return, as a read with universal newlines leaves none. `disk` is `baseline`,
  now and then with each newline a carriage return and a newline, `planned`, so
  too, a changed copy of either, or null; `now` is drawn as a writer's stamp is.

- **File checks.** v1's checks of one file stand behind `lint_file`, which takes
  `text`, the text of a file; `path`, where the file is below a wiki's root, an
  index where its name is `_index.md` and a page otherwise; `planned`, the text
  `update` would write to it; `refusal`, the reason a planner keeps its block as
  written, or null; and `format` and `titles_required`, the timestamp format and
  the titles policy. Each side writes `text` as the file at `path` below a
  wiki's root of its own, which it removes once the file is checked, reads it
  back as `lint` reads a file, and gives the wiki the two policies as its
  settings would. v1's helpers then run in the order `lint` runs them on a file:
  `_lint_regions`, `_diff`, `_lint_unrepairable` where the file holds a block,
  the six checks of the block, `_lint_link_desc` on each row of an index but its
  parent's, `_lint_wrap_mangles` and `_lint_content_controls`. It returns the
  issues and then the notes, each as `_lint_document` writes its row, or v1's
  `IndexError` where a check meets a key line with no colon. `text` takes every
  index of the corpora, and every page where the run reads them, with `path` the
  file's own (`located`), `planned` the text itself and `format` v1's default; a
  drawn one opens most often with a block of the fields each check tells apart,
  a long desc now and then among them, above the rows of an index or a page's
  heading, and ends with lines drawn as the masks read a page. A drawn `planned`
  is the text, most often with each carriage return read as a newline as v1's
  planner reads it, so a file of carriage returns differs from it in its line
  endings alone; or the text with its final newline or blank lines at its end
  changed, or with its lines changed as the second sequence of a diff is. A
  drawn `format` is v1's default most often, else the default with an offset, a
  format of dates alone, in which some drawn stamps read, or a policy's format.

- **Link checks.** v1's checks of the wikilinks of a file's prose stand behind
  `lint_stale_links`, which takes `root`, a wiki's root on disk from the pool
  `roots`; `path`, a markdown file of its tree as a walk spells it; `content`,
  the prose, or null for the file's own as `lint` reads it, the body of a page
  or the text below an index's delimiter; and `strict`, which each side gives
  the wiki as `lint.strict` would. Each side reads the exclude and links blocks
  first, as `lint`'s check of the settings does, and runs `_lint_stale_links` on
  a wiki whose fence no walk has drawn. It returns the issues and then the
  notes, each as `_lint_document` writes its row, or v1's `ValueError` where a
  block of the settings or a guest a link's verdict needs fails. A drawn `path`
  is a file of the tree whose text reads as UTF-8; a drawn `content` is null
  most often, else the lines of a page as the masks read one with links put
  among them: each names a target as `external_target`'s are drawn, now and then
  an earlier one again, with an anchor, display text, a table's escaped pipe,
  white space at either end or an embed's `!`, or is junk no target is read
  from, and sits in prose, a code span, a comment, indented code, a fenced block
  or a `no-lint` region. It draws at most `DRAWN_ON_DISK` cases. The verdicts
  follow the file system's rules of case and normal form, so a run on each host
  holds the engine to v1 there.

- **A pattern of the loader.** At the start of each run the reference side lists
  every pattern of the loader v1 reads a block with, as the installed package
  holds it: where it holds it, its text and its flags. Each must have the row of
  the format map that names that place, with that text and those flags, and each
  such row a pattern; a place that holds two patterns, a row for a place the
  loader does not hold, and a text or flags that differ are each a finding
  (`library`). So a pin that moves the loader to another text fails every run
  until the map and the engine follow it, and each row is held to the engine as
  a pattern of v1 is.

- **Listing.** What an engine lists is held to what v1 has. A function or a
  pattern of the format map must be at a path its row states (`home`). Something
  of v1 must stand behind every name: a function of the reference side, a
  character table, or a pattern text the format map states under flags of `i`,
  `m`, `s` and `x` (`counterpart`). A method is held to its row by its type: an
  engine lists one whose `impl` stands outside the module of its type as that
  module, `<impl`, the type's path, `>` and the method, and the format map names
  it as the type's path and the method, whichever module holds it. An engine
  that answers for a writer of a block answers for each name that checks it too
  (`unchecked`, Writers and Repairs above), at the path of the writer's row. A
  name of the format map the engine does not answer for waits, on the crates its
  rows' paths open with, and so does a test that the routing table sends to the
  probe with no `target`, on the crate its row names; a `target` the engine does
  not answer for is a finding (`routed`). The run prints how many wait and on
  which crates. Under `--every` a name that waits on a crate
  `parity/ported.toml` lists is an `unported` finding: a crate is listed once
  the engine answers for every name of the format map on its paths and every
  test routed to the probe on it, so a name of it that waits is one the port
  left out, while the names of a crate not yet listed wait. A list of every
  member of the workspace holds the engine to the whole map, as a release asks.

- **Suite cases.** The run records v1's format tests (Replay, Format Calls) and
  binds every call of a function the second side answers for by v1's own
  signature, so the case names each parameter, the defaults among them. A call
  the signature does not take is `unbound`, and one with no JSON form
  `unformed`. The run names a clock for the recording (Replay, Recorder), so two
  runs record the same calls, stamps and all.

- **Drawn cases.** `parity/inputs.py` states what each parameter of a function
  takes, as a kind, and a kind draws a value from the run's seed: it writes one
  from its own grammar, or changes one the parameter is known to take, from the
  recorded calls and a sample of its pool. `--cases N` draws that many cases for
  each function. A row must name the parameters of v1's function, in order
  (`parameters`), and a function an engine answers for with no row is
  `ungenerated`: no ported function goes without drawn cases. `--seed` names the
  seed, zero by default, and `--fresh` draws one. A draw turns on the seed, on
  the recorded calls, with `--corpora`, on a sample of each pool that the seed
  chooses, and on the interpreter that runs the harness, since some kinds walk a
  pattern with its `re` parser or write a stamp with its `strftime`. So one seed
  gives the same cases again wherever the recorded calls, the corpora and that
  interpreter are the same. `.python-version` names the interpreter, the line
  that prints the seed prints its version, and the result file records it as
  `host.python`. A kind may be drawn beside another parameter of the case, which
  it names: it is drawn after the others and handed that parameter's value, as a
  stamp is written in the format the case reads it by and the second sequence of
  a diff is a changed copy of the first. The case still names its parameters in
  the order of the row. A row may instead be a joint row, which draws all the
  arguments of a case at once, so that one argument is what v1 makes of another:
  its draw may ask the reference side what a function of v1's returns, and goes
  on from the answer. The draws of a batch of cases run side by side, and their
  questions go to the reference side together, in a run for each round of them,
  so one seed still gives one sequence of cases. Each parameter of a joint row
  still has a kind, which names its pool and the values it is known to take, and
  the case names its parameters in the order of the row.

- **Corpus cases.** With `--corpora`, each corpus is read from a snapshot, which
  is then removed: every Markdown file below the wiki root, outside the folders
  whose names open with a dot, that is no link. A parameter whose kind names a
  pool is given every value of the pool once, with the other parameters drawn,
  except one whose kind fixes the value it takes there (`fixed`), such as the
  delimiter of an index, which takes the one v1's callers give: `blocks` holds
  the block the reference side cuts from each file, and `indexes` the text of
  each `_index.md`. With `--pages`, `pages` holds the text of every file, and a
  kind that takes the text of a page (`wider`), as `parse_page`, `body_words`,
  the masks and the scans of `lint` do, or the lines of a file, as
  `extract_frontmatter` does, takes it in place of `indexes`; the full gate
  passes it (Gates), and any other run reads the indexes alone, a pool a
  fraction the size. `trees` holds a case for each run of 1,000 paths below the
  wiki root, folders, links and files below a folder whose name opens with a dot
  among them, but none in a folder git keeps its own data in, in the order of a
  walk that sorts each folder: the wiki's exclude patterns, as its settings list
  them, beside the run. Such a value is a whole case, which gives every
  parameter its argument (`whole`), so each corpus's patterns meet every path of
  its tree. `roots` holds a wiki's root beside each folder a walk starts from,
  as the Walk paragraph above states, and keeps the snapshot until the run ends.
  `plan roots` holds those, and the same of a second snapshot of each corpus and
  a copy of each fixture family whose wiki has every `_index.md` deleted,
  outside the folders whose names open with a dot, so a plan builds every index
  again; those copies are removed when the run ends too. `--pages` with no
  `--corpora` exits 2. A kind that takes a file's text may name the parameter
  that takes the file's path below its wiki's root in such a case (`located`). A
  kind may cut each value of its pool into the parts its parameter takes, such
  as the lines of a block or its fields: the parameter is then given every
  distinct part of the pool once, with the file of the first value that holds it
  as its origin, and the values a draw changes are the parts of the sample. A
  file that is no UTF-8 text is counted and gives nothing. The pools are read
  only when a function of the run has such a parameter. A function with a row
  that is given no value of a pool is a finding (`unpooled`), unless `UNPOOLED`
  of `parity/inputs.py` names it as one that takes no block and no index: a row
  that states a block as plain text fails the run and does not pass with no
  corpus case.

- **Given cases.** `--requests FILE` names a JSON Lines file of requests, each
  an object of a `name` and its `args`, and puts each request to both sides as a
  case of its own source, `given`, besides the cases of the other sources. A
  line that is no such object, and a request for a function the run does not
  compare case by case (one `--name` leaves out, one the second side does not
  answer for, or a character table), exit 2 before anything is asked. The file
  carries cases no generator draws, such as the inputs of an earlier study, and
  never enters the repository when its text is private.

- **Tables.** A character table (Character Tables) is one case over every code
  point: the engine answers the ranges a set holds, or each code point a mapping
  holds with what it maps to, from a lookup of every code point, and the answer
  is held to what the reference side's interpreter answers. A difference names
  the first code point.

- **Held text.** An engine's text holds no half of a surrogate pair. A case with
  such a text in an argument is not put to an engine and is counted as `unheld`;
  where a recorded call is one, that is a finding unless the routing table names
  every test that made the call. A kind writes no such text of its own.

- **Refusal.** `refused` is a difference, unless a parameter of the case is an
  input of registry entry D3 (its kind says which: a pattern, a zone or the
  bytes of a settings file, whose naming pattern and zone the judge reads) and
  the judge of the reference side calls the argument outside the supported set
  (Registry, Classifiers). Such a case is counted as `excused`. A pattern is
  judged under the flags of the case, which a parameter whose kind is judged as
  `flags` gives as letters. A zone file v1 refuses is no such refusal: an engine
  answers v1's error with v1's reason (Timestamps, above).

- **A pattern `re` does not take.** Where a parameter of the function takes a
  pattern and the reference side raised an error of `re`'s own (`re.error`,
  `OverflowError` or `RecursionError`; from Python 3.13 on an answer names the
  first `PatternError`), an engine that raised agrees, whatever type and text
  its answer gives: the words are the library's, which registry entry D1
  excuses. Such a case is counted as `excused`. An engine that refused the case
  is judged as any refusal is, and the judge calls no pattern outside the set
  that `re` itself rejects but one nested deeper than a second engine's parser
  reads (Registry, Classifiers), so any other such refusal is a difference. An
  engine that returned a value is a difference, and so is one that raised where
  the reference side returned. The `ValueError` of `int` for a number longer
  than it reads is not one of `re`'s own, so it is compared whole.

- **A JSON text `json` does not take.** Where a parameter of the function takes
  a JSON text and both sides raised a `JSONDecodeError`, they agree, whatever
  text each gives: the reference side's text is then the one plain `json.loads`
  raises on the text, the library's words, which registry entry D1 excuses. Such
  a case is counted as `excused`. Any other error is compared whole: v1's strict
  reader words its refusals itself, so a refusal against a syntax error, or in
  other words, is a difference.

- **Findings.** Besides those above: a name listed twice (`listing`), a request
  a probe does not take (`invalid`), a run of the engine's probe that leaves no
  identity record (`identity`), a probe that fails after its last answer
  (`exit`), and a format test of v1 that does not pass.

- **Result.** `<out>/probe.json` holds the sides, the seed, and for each
  function its two paths, its cases by source (`unset` and `tzdata` among them,
  Timestamps), and how many were unheld, excused, not asked and different, the
  cases that name a drawn zone file under each set of its classes
  (`zone_files`), with how many of them v1 refuses the file in, and for a
  pattern also its operations and how many cases held a match; what waits; the
  corpora read; the findings; and up to twenty differences of each function,
  each with its case and both answers. `--name NAME` (repeatable) compares those
  functions alone. The command exits 0 when there is no difference and no
  finding and then removes its work folder, 1 when there is one, and 2 on a
  function `--name` gives that the second side does not answer for, on `--every`
  with no engine, and where `replay` does.
