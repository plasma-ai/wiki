//! Tests for the `map` command that v1's tests do not hold: the order of
//! its checks, a repeated number option, the line that says why a tree is
//! empty, the notice of an index with no delimiter, the size summary, the
//! cache it writes in a file of its own, and a scope's index that fails to
//! read before git is asked. Every test of v1's also runs against the binary
//! in the v1 comparison.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;

/// The index of the folder `core`, with no delimiter below its rows.
const CORE: &str = "---\nname: core\n---\n\n# core\n\n[[_index|..]]\n\n[[core/design|design]]: A design document.\n";

/// The page `core/design.md`.
const DESIGN: &str = "---\nname: design\n---\n\n# design\n\nThe widget subsystem.\n";

/// Checks the tree with a notice of an index that lacks its delimiter, the
/// size summary of the same tree, and the line that says why a tree is
/// empty: no line where the scope's index lacks its delimiter.
#[test]
fn map_prints_the_tree_its_notices_and_why_it_is_empty() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(
        &sandbox,
        "[[core/_index|core/]]: The core section.\n\n",
        &[("core/_index.md", CORE), ("core/design.md", DESIGN)],
    )?;
    let path = root.display().to_string();
    let map = |args: &[&str]| {
        let mut argv = vec!["map", "--path", &path];
        argv.extend(args);
        sandbox.run(&argv)
    };
    assert_snapshot!(map(&[])?, @"
    core/ (7/12): The core section.
      design (5): A design document.
    ------- stderr -------
    warning: core/_index.md is missing its *** delimiter; run `wiki update`
    ");
    assert_snapshot!(map(&["--stat"])?, @"
    2 lines, 64 chars, 10 words
    ------- stderr -------
    warning: core/_index.md is missing its *** delimiter; run `wiki update`
    ");
    assert_snapshot!(map(&["--category", "x"])?, @"
    No entries match.
    ------- stderr -------
    warning: core/_index.md is missing its *** delimiter; run `wiki update`
    ");
    assert_snapshot!(map(&["core", "--no-markdown"])?, @"
    ------- stderr -------
    warning: core/_index.md is missing its *** delimiter; run `wiki update`
    ");

    let empty = wiki(&sandbox, "", &[])?;
    let path = empty.display().to_string();
    assert_snapshot!(sandbox.run(&["map", "--path", &path])?, @"Wiki is empty.");
    Ok(())
}

/// Checks that a limit of a description and the Markdown filter given on
/// the command line reach the tree, and that a run that fails prints v1's
/// line and exits 2.
#[test]
fn the_options_reach_the_tree_and_a_failure_is_printed() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(
        &sandbox,
        "[[core/_index|core/]]: The core section.\n\n",
        &[("core/_index.md", CORE), ("core/design.md", DESIGN)],
    )?;
    let path = root.display().to_string();
    let map = |args: &[&str]| {
        let mut argv = vec!["map", "--path", &path];
        argv.extend(args);
        sandbox.run(&argv)
    };
    assert_snapshot!(map(&["--desc-limit", "12", "--markdown"])?, @"
    core/ (7/12): The core ...
      design (5): A design ...
    ------- stderr -------
    warning: core/_index.md is missing its *** delimiter; run `wiki update`
    ");
    assert_snapshot!(map(&["nope"])?, @"
    ------- stderr -------
    error: Wiki folder not found: 'nope'
    [exit status: 2]
    ");
    Ok(())
}

/// Checks that the options are checked in v1's order, before the wiki is
/// found: an empty `--path`, then the depth, then the limit of a
/// description.
#[test]
fn the_options_are_checked_in_v1s_order() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["map", "--path", "", "--depth=-1"])?, @"
    ------- stderr -------
    error: Invalid value: --path must not be empty.
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["map", "--desc-limit", "-2", "--depth=-1"])?, @"
    ------- stderr -------
    error: Invalid value: --depth must be >= 0.
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["map", "--desc-limit", "-2"])?, @"
    ------- stderr -------
    error: Invalid value: --desc-limit must be >= -1.
    [exit status: 2]
    ");
    Ok(())
}

/// Checks that every value of a repeated number option is read as a
/// number, so one that is no number is a usage error wherever it stands,
/// before the clock is judged; and that the last value wins, a negative
/// `--desc-limit` among them.
#[test]
fn every_value_of_a_repeated_number_option_is_read() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["map", "--depth", "1", "--depth=-1"])?, @"
    ------- stderr -------
    error: Invalid value: --depth must be >= 0.
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["map", "--desc-limit", "1", "--desc-limit", "-2"])?, @"
    ------- stderr -------
    error: Invalid value: --desc-limit must be >= -1.
    [exit status: 2]
    ");
    let frozen = |args: &[&str]| {
        let mut command = sandbox.command(args);
        command.env("WIKI_FREEZE_TIME", "2026-01-02T03:04:05Z");
        sandbox.observe(command)
    };
    let first = frozen(&["map", "--depth", "x", "--depth", "1"])?;
    let last = frozen(&["map", "--depth", "1", "--depth", "x"])?;
    assert_eq!(first.to_string(), last.to_string());
    assert_snapshot!(first, @"
    ------- stderr -------
    error: invalid value 'x' for '--depth <INTEGER>': invalid digit found in string

    For more information, try '--help'.
    [exit status: 2]
    ");
    Ok(())
}

/// Checks that the counts go to the cache file of 2.0, beside a
/// `.gitignore` that keeps git off the folder, and that v1's file is never
/// made or read: a v1 cache that holds another count changes nothing.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn the_counts_are_cached_in_a_file_of_their_own() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(
        &sandbox,
        "[[core/_index|core/]]: The core section.\n\n",
        &[("core/_index.md", CORE), ("core/design.md", DESIGN)],
    )?;
    let cache = root.join(".wiki/cache");
    fs::create_dir_all(&cache)?;
    fs::write(cache.join("word_counts.json"), "{\"core/design.md\": 1}\n")?;
    let path = root.display().to_string();

    let mapped = sandbox.run(&["map", "--path", &path, "--depth", "0", "--no-desc"])?;
    assert_snapshot!(mapped, @"core/ (7/12)");
    assert_eq!(fs::read(cache.join(".gitignore"))?, b"*\n");
    assert_eq!(
        fs::read(cache.join("word_counts.json"))?,
        b"{\"core/design.md\": 1}\n"
    );
    let written = String::from_utf8(fs::read(cache.join("word_counts.v2.json"))?)?;
    let keys: Vec<&str> = written
        .split('\n')
        .filter(|line| line.starts_with("  \""))
        .collect();
    assert_eq!(
        keys,
        [
            "  \"_index.md\": {",
            "  \"core/_index.md\": {",
            "  \"core/design.md\": {"
        ]
    );
    Ok(())
}

/// Checks that a root index that fails to read ends the run before git is
/// asked for the fence, with or without categories, as v1 reads the scope's
/// index before it lists the scope: a repository with no git on the `PATH`
/// prints the error alone.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_scope_index_that_fails_to_read_asks_git_nothing() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    let root = wiki(&sandbox, "", &[("page.md", "text\n")])?;
    fs::write(
        root.join("_index.md"),
        b"---\nname: w\n---\n\n# caf\xe9\n\n***\n",
    )?;
    let path = root.display().to_string();
    for options in [&["--no-words"][..], &["--no-words", "--category", "x"]] {
        let mut command = sandbox.command(&["map", "--path", &path]);
        command.args(options).env("PATH", "/nonexistent");
        assert_eq!(
            sandbox.observe(command)?.to_string(),
            "------- stderr -------\n\
             error: _index.md: not valid UTF-8 at byte 22; re-save the file as UTF-8\n\
             [exit status: 2]\n",
            "{options:?}"
        );
    }
    Ok(())
}

/// Checks that a root index that is a FIFO, whose read would wait for a
/// writer, fails `map --no-words` at once with v1's words and exit 2: the
/// map reads the root index for the wiki's name, though it counts no words.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs `mkfifo` from its own `PATH` in the tree it builds"
)]
fn a_root_index_that_is_a_fifo_fails_the_map() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, "", &[("page.md", "text\n")])?;
    fs::remove_file(root.join("_index.md"))?;
    let made = Command::new("mkfifo")
        .arg(root.join("_index.md"))
        .status()?;
    anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
    let path = root.display().to_string();
    assert_snapshot!(sandbox.run(&["map", "--path", &path, "--no-words"])?, @"
    ------- stderr -------
    warning: [ROOT]/work/e: wiki root is missing its _index.md; restore it from git or run `wiki update` to rebuild it
    error: Cannot read _index.md (not a regular file).
    [exit status: 2]
    ");
    Ok(())
}

/// Writes a wiki at `w` in the sandbox's working folder whose root index
/// holds `rows` above its delimiter, with `files`, each a path below the
/// root and its text, and returns its root.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn wiki(sandbox: &Sandbox, rows: &str, files: &[(&str, &str)]) -> TestResult<PathBuf> {
    let root = sandbox.work().join(if rows.is_empty() { "e" } else { "w" });
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        format!("---\nname: w\n---\n\n# w\n\n{rows}***\n"),
    )?;
    for (name, text) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap_or(&root))?;
        fs::write(path, text)?;
    }
    Ok(root)
}
