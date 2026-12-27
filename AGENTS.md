# Working on wiki

Wiki manages Markdown trees. Each folder has an `_index.md`, and
`.wiki/settings.json` declares a root. The tool owns generated frontmatter and
index rows. Preserve authored content below the `***` delimiter. See
[the CLI reference](docs/cli/index.rst) for command behavior and
[the skill](wiki/skills/wiki/SKILL.md) for working examples.

Read the parent `AGENTS.md` where present. Answer questions directly. Wait for a
request before editing, and leave the user's changes and staging area intact.
Keep private workspaces and project names out of public changes.

## Build and check

Use the Rust version in `rust-toolchain.toml` and the tool versions in
[the workflows](.github/workflows). The build needs a C compiler and linker. The
plugin tests need Node.js on `PATH`. Run from the repository root.

```bash
rustup toolchain install
uv sync --group lint --group docs
cargo run --locked -- --help
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo nextest run --workspace --all-targets --all-features --locked
cargo test --workspace --doc --all-features --locked
uv run --no-sync pre-commit run --all-files
```

For a focused run, use a test name, for example
`cargo nextest run -p wiki-cli --locked 'map::'`. Exercise the real binary in a
temporary directory. Set a disposable `HOME` when trying `wiki install`. A home
install can replace existing skill links. A project install writes under the
current directory.

Use behavior tests for file contents, command output, failure order and exit
status. Include the case that would have failed before a fix. Check JSON as data
and compare file contents and command streams without trimming whitespace. The
integration test binaries use standard library calls to create fixtures and run
children. Their Clippy exception applies only to those binaries. Production code
uses the wrappers named in `clippy.toml`.

## Readability

Start with the next likely change. Can a reader find the rule, see what can fail
and change it in one place?

- Share decisions that must stay in sync. Two caches can share a lock policy and
  still need independent schema versions.
- Keep the order of work visible at the entry point. Group details with the data
  they use. Split a module when its parts change for different reasons.
- Read names at the call site. Use domain terms and prefer a named choice such
  as `Create` or `Replace` when a boolean would need a comment.
- Derive values from inputs and existing defaults. Name limits and tuning values
  near their owner, include units and explain the constraint or tradeoff. Keep
  ordinary arithmetic and obvious syntax literal.
- Explain invariants and surprising behavior once. Check the result through the
  public workflow, including failure order and any relevant boundaries.

## Where to change behavior

- [wiki-cli](crates/wiki-cli/src) parses arguments, captures the environment,
  handles signals and formats output. Start in `app/<command>.rs`. An engine
  operation returns a `Run` with a result and ordered notices. Report notices
  even on failure. Keep stdout for data, stderr for status and diagnostics.
  Quote unsafe file names in diagnostics through `wiki_pytext::path`.
- [wiki-core](crates/wiki-core/src) implements commands. Use `root` for root
  discovery, `name` to resolve user input, `walk::Listing` for the shared
  directory view and `RelativePath` for paths below the root. Read settings
  through `Settings`. Update, new, lint, map, search and match validate the
  whole file. Read, config and the merge driver load only the blocks they need.
- [wiki-format](crates/wiki-format/src) handles frontmatter, page text and index
  rows in memory. Keep byte offsets distinct from character counts. Preserve
  line endings, final newlines and untouched text.
- [wiki-pytext](crates/wiki-pytext/src) handles Unicode, paths, regex syntax,
  timestamps and JSON. Use its text and path helpers for wiki content and
  logical page names. Compile user patterns through `re::Pattern` so syntax and
  resource limits are consistent. For internal formats such as Git output or
  ASCII headers, follow the format's own rules. To update Unicode, run
  `python3.14 crates/wiki-pytext/generate_unicode.py` with a Python release
  whose Unicode version matches `unicode-normalization`. The checked-in tables
  keep that step out of the build.
- [wiki-yaml](crates/wiki-yaml) wraps the vendored translation of libyaml.
  Preserve the documented simple-key limit when updating the vendor source.
  Check changes to the reader with Miri and run the YAML and format fuzz targets
  as shown in [tests.yaml](.github/workflows/tests.yaml). Keep unsafe operations
  isolated and document the invariants of each one.

## Changes that need extra care

- **Writes.** Check the whole proposed operation before the first write. For
  symlinks, use the shared rules in `tracked`, including the logical path the
  shell used, the project's shared skills directory, and each file a database
  can create beside itself. Check a file's type on its open handle. Avoid
  blocking on a FIFO. Use `filesystem::write_managed` for updates and new
  sections so the write uses the same open parent directory as the final check.
  Preserve edits made between planning and writing. Use
  `filesystem::write_atomic` for general file replacement.
- **Planning and lint.** Pages and indexes are parsed in parallel. An index may
  only see changes from files earlier in planning order. Lint sees the whole
  plan. Keep notices, the first error and writes in deterministic order,
  including with `WIKI_THREADS=1`. Read the clock through `clock` so one run
  uses a consistent timestamp.
- **Search and counts.** Name caches for their contents. Keep format versions
  with the data that depends on them. Rebuild derived entries from source files.
  Preserve saved snapshots and unfamiliar databases. Compare a warm query after
  an edit, rename or deletion with a fresh build. Measure time and memory on a
  representative tree before adding a fast path.
- **Git.** Use `git::Git` and `child` for subprocesses so repository discovery,
  paths with unusual bytes and interrupts are handled consistently. The hidden
  `_merge` driver also runs the embedded `wiki/_assets/git/merge_index.sh`. Test
  actual merges, including conflicts in authored text and the fallback when the
  binary is absent.
- **Compatibility.** Test the contracts people depend on, including Markdown,
  settings, machine-readable output and exit codes. Keep upgrade checks at the
  boundary where old data enters. Explain any intentional changes in
  [the changelog](CHANGELOG.md).

## Packaging

Maturin packages the `wiki-cli` binary. The build embeds the skill and assets
from `wiki/`. Check the source distribution as well as the wheels when changing
those files. Keep the plugin manifests pointing at the same skill. Check the
template pinned in `.cruft.json` for shared tooling changes. Review conflicts
against the rendered template. The Rust lint workflow warns about available
updates so they can land separately. An invalid pin or unresolved patch conflict
fails CI.

Build wheels for distribution with
`WIKI_BUILD_WHEEL=1 maturin build --release --locked`. Pass the variable into
build containers too. Any value selects a wheel build. Leave it unset for
development builds so `wiki install --link` can use the checkout. The
[build workflow](.github/workflows/build.yaml) checks the binary's build ID
against the commit and verifies license files. Build both static musl wheels
with the allocator features in the matrix. Using mimalloc for both Rust and C
speeds up searches. Skipping explicit requests for huge pages reduces peak
memory. Keep the static linkage check and the musl notices for both
architectures. The ARM64 Linux wheel runs on both glibc and musl systems. Build
it with both sets of compatibility tags and test that same wheel on both
runtimes.

After changing dependencies, run the supply-chain checks and regenerate the
notices with the version of cargo-about pinned in the workflow.

```bash
cargo deny --locked check bans licenses sources
cargo shear --locked
cargo about generate --frozen --fail --manifest-path crates/wiki-cli/Cargo.toml \
  --config about.toml --output-file THIRD-PARTY-NOTICES.txt about.hbs
```

On a toolchain update, check the Rust and compiler-builtins notices against the
toolchain, and `licenses/musl/RELEASES` against the musl library in each target.
Preserve upstream notice files byte for byte.
