//! Tests for `update --check` that v1's tests do not hold: the flag the
//! parser requires until the engine writes, the order of the checks, each
//! form of the notices, the files that would change and the exit code, and
//! a run that SIGINT or SIGTERM stops while `git status` is still running.
//! Every test of v1's also runs against the binary through the parity
//! harness.

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;

/// The longest a test waits for a run to reach a step, or to end once it is
/// asked to stop, far above the time it needs.
const DEADLINE: Duration = Duration::from_secs(10);

/// How often a test looks whether a run has reached a step.
const POLL: Duration = Duration::from_millis(20);

/// The number of SIGTERM.
const SIGTERM: i32 = 15;

/// The index of a folder with a row to a page that is gone and with none to
/// the pages it holds.
const NOTES: &str = "---\nname: notes\ndesc: The notes.\n---\n\n# notes\n\n[[_index|..]]\n\n[[notes/gone|gone]]: Gone.\n\n***\n";

/// Checks that a command line without `--check` is a usage error, so plain
/// `update` never runs as a check, and that the options are checked in
/// v1's order before the wiki is found: an empty `--path`, then `--full`
/// with `--count`.
#[test]
fn check_is_required_and_the_options_are_checked_in_v1s_order() -> TestResult {
    let sandbox = Sandbox::new()?;
    let plain = sandbox.run(&["update", "--path", "nowhere"])?;
    assert_eq!(plain.status.code(), Some(2));
    assert_eq!(plain.stdout, "");
    assert!(plain.stderr.contains("--check"), "{}", plain.stderr);
    assert_snapshot!(sandbox.run(&["update", "--check", "--path", "", "--full", "--count"])?, @"
    ------- stderr -------
    Error: Invalid value: --path must not be empty.
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["update", "--check", "--count", "--full", "--path", "nowhere"])?, @"
    ------- stderr -------
    Error: Invalid value: --full and --count are mutually exclusive.
    [exit status: 2]
    ");
    Ok(())
}

/// Checks the files a check would change and its exit code 1, with the
/// notices condensed by default and with `--count`, and each worded as
/// pending under `--full`; then, once the files are as planned, that
/// nothing would change and the check exits 0.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn a_check_lists_what_would_change_with_its_notices_in_each_form() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    let check = |args: &[&str]| {
        let mut argv = vec!["update", "--check", "--path", &path];
        argv.extend(args);
        sandbox.run(&argv)
    };
    assert_snapshot!(check(&[])?, @"
    Would update: notes/alpha.md
    Would update: notes/beta.md
    Would update: notes/_index.md
    Would update: _index.md

    4 files would change (run without --check to apply).
    ------- stderr -------
    Would adopt 2 bare pages
    Would prune 1 broken link
    Would add 2 new links
    [exit status: 1]
    ");
    assert_eq!(check(&["--count"])?.to_string(), check(&[])?.to_string());
    assert_snapshot!(check(&["--full"])?, @"
    Would update: notes/alpha.md
    Would update: notes/beta.md
    Would update: notes/_index.md
    Would update: _index.md

    4 files would change (run without --check to apply).
    ------- stderr -------
    Would adopt bare page: notes/alpha.md (would seed title: from its H1)
    Would adopt bare page: notes/beta.md
    Would prune link: [[notes/gone|gone]] from notes/_index.md
    Would add link: [[notes/alpha|alpha]] in notes/_index.md
    Would add link: [[notes/beta|beta]] in notes/_index.md
    [exit status: 1]
    ");

    // The texts v1's update writes.
    for (file, text) in [
        (
            "_index.md",
            "---\nname: w\ndesc: A wiki.\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# w\n\n[[notes/_index|notes/]]: The notes.\n\n***\n",
        ),
        (
            "notes/_index.md",
            "---\nname: notes\ndesc: The notes.\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# notes\n\n[[_index|..]]\n\n[[notes/alpha|alpha]]: ...\n\n[[notes/beta|beta]]: ...\n\n***\n",
        ),
        (
            "notes/alpha.md",
            "---\nname: notes/alpha\ntitle: Alpha\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# Alpha\n\nText.\n",
        ),
        (
            "notes/beta.md",
            "---\nname: notes/beta\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# notes/beta\n\nText.\n",
        ),
    ] {
        fs::write(root.join(file), text)?;
    }
    assert_snapshot!(check(&[])?, @"Nothing to update.");
    Ok(())
}

/// Checks that a lone notice of a kind that changes no file prints as it
/// is, that two of a kind count into its line with the closing line that
/// says how to list them, and that the notices print before the error that
/// ends a check.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn notes_are_counted_from_two_and_print_before_the_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    fs::write(
        root.join(".wiki/settings.json"),
        "{\"naming\": {\"validate\": [\"identifier\"]}}\n",
    )?;
    fs::write(root.join("notes/bad name.md"), "x\n")?;
    let check = || sandbox.run(&["update", "--check", "--path", &path, "notes"]);
    let lone = check()?;
    assert!(
        lone.stderr
            .contains("Skipping notes/bad name.md: invalid name (fails the 'identifier' rule)\n"),
        "{}",
        lone.stderr
    );
    assert!(!lone.stderr.contains("--full"), "{}", lone.stderr);

    fs::write(root.join("notes/other bad.md"), "x\n")?;
    fs::write(root.join("notes/beta.md"), "<<<<<<< HEAD\n")?;
    fs::write(
        root.join(".wiki/settings.json"),
        "{\"naming\": {\"validate\": [\"identifier\"]}, \"bogus\": 1}\n",
    )?;
    assert_snapshot!(check()?, @"
    ------- stderr -------
    .wiki/settings.json: unknown key 'bogus' (ignored)
    Error: Merge conflict markers in: notes/beta.md; resolve them and rerun.
    [exit status: 2]
    ");
    fs::write(
        root.join(".wiki/settings.json"),
        "{\"naming\": {\"validate\": [\"identifier\"]}}\n",
    )?;
    fs::write(root.join("notes/beta.md"), "x\n")?;
    let counted = check()?;
    assert!(
        counted.stderr.contains("\nSkipped 2 invalid names\n")
            && counted
                .stderr
                .ends_with("\nRun with --full to list each line.\n"),
        "{}",
        counted.stderr
    );
    Ok(())
}

/// Checks that a signal while `git status` is still running stops the run
/// long before git would end, with nothing on stdout, as v1 is stopped:
/// after SIGINT the run prints the notice it holds and `Interrupted.` and
/// exits 130, and SIGTERM, which ends v1 before it prints what it holds,
/// ends the run by the signal with nothing on stderr.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes a stand-in `git`, finds the real one on its own `PATH`, and waits for a file the stand-in writes"
)]
fn a_signal_while_git_status_runs_stops_the_run_as_it_stops_v1() -> TestResult {
    let real = env::var_os("PATH")
        .and_then(|path| {
            env::split_paths(&path)
                .map(|folder| folder.join("git"))
                .find(|program| program.is_file())
        })
        .ok_or_else(|| anyhow::anyhow!("git should be on the tests' `PATH`"))?;
    for (name, code, signal, stderr) in [
        (
            "INT",
            Some(130),
            None,
            ".wiki/settings.json: unknown key 'bogus' (ignored)\nInterrupted.\n",
        ),
        ("TERM", None, Some(SIGTERM), ""),
    ] {
        let sandbox = Sandbox::new()?;
        let root = wiki(&sandbox)?;
        fs::write(root.join(".wiki/settings.json"), "{\"bogus\": 1}\n")?;
        sandbox.git(&root, &["init", "-q"])?;
        let bin = sandbox.work().join("bin");
        let started = sandbox.work().join("started");
        stand_in(&bin, &real, &started)?;
        let path = root.display().to_string();
        let mut command = sandbox.command(&["update", "--check", "--path", &path]);
        let mut search = bin.into_os_string();
        search.push(":/usr/bin:/bin");
        command
            .env("PATH", search)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let begun = Instant::now();
        let child = command.spawn()?;
        while !started.exists() {
            anyhow::ensure!(begun.elapsed() < DEADLINE, "git status should start");
            thread::sleep(POLL);
        }
        signal::send(&child, name)?;
        let output = child.wait_with_output()?;
        assert!(begun.elapsed() < DEADLINE, "{:?}", begun.elapsed());
        assert_eq!(output.status.code(), code, "{name}");
        assert_eq!(output.status.signal(), signal, "{name}");
        assert_eq!(String::from_utf8(output.stderr)?, stderr, "{name}");
        assert_eq!(String::from_utf8(output.stdout)?, "", "{name}");
    }
    Ok(())
}

/// Writes to `bin` a stand-in `git` that, for a `status`, makes the file
/// `started` and then sleeps far past the test, and hands every other call
/// to the real git at `real`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the stand-in it runs"
)]
fn stand_in(bin: &Path, real: &Path, started: &Path) -> TestResult {
    fs::create_dir_all(bin)?;
    let program = bin.join("git");
    fs::write(
        &program,
        format!(
            "#!/bin/sh\nfor arg; do if [ \"$arg\" = status ]; then : > '{}'; exec sleep 60; fi; done\nexec '{}' \"$@\"\n",
            started.display(),
            real.display()
        ),
    )?;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// Makes a declared wiki at `w` in the sandbox's working folder, whose
/// folder `notes` holds an index with a row to a page that is gone, and two
/// bare pages, the first with a heading; and returns its root.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn wiki(sandbox: &Sandbox) -> TestResult<PathBuf> {
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::create_dir_all(root.join("notes"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        "---\nname: w\ndesc: A wiki.\n---\n\n# w\n\n[[notes/_index|notes/]]: The notes.\n\n***\n",
    )?;
    fs::write(root.join("notes/_index.md"), NOTES)?;
    fs::write(root.join("notes/alpha.md"), "# Alpha\n\nText.\n")?;
    fs::write(root.join("notes/beta.md"), "Text.\n")?;
    Ok(root)
}
