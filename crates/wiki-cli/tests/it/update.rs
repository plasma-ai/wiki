//! Tests for `update` that v1's tests do not hold: the order of the checks,
//! each form of the notices, the files a write changes or a check would
//! change and the exit code; a run that SIGINT or SIGTERM stops while `git
//! status` is still running, and one that each signal that stops a run
//! stops while the files are written; a stream closed once the files are
//! written; a write that fails after others; names written as UTF-8 under
//! any locale; and a name that is not UTF-8 outside the folder a write
//! names, refused before it writes. Every test of v1's also runs against
//! the binary in the v1 comparison.

use std::fs;
use std::io;
use std::io::BufRead as _;
use std::io::BufReader;
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use insta::assert_snapshot;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::git;
use crate::support::signal;
use crate::support::spawned::Spawned;

/// The instant the runs that are compared are stamped at.
const FROZEN: &str = "2026-03-04T05:06:07Z";

/// The count of folders of the wiki whose writes a signal stops.
const FOLDERS: usize = 20;

/// The count of bare pages in each of its folders: enough that the writes
/// outlast the wait for the first of them and the signal's arrival.
const PAGES: usize = 60;

/// The text of each of its pages.
const BARE: &str = "Text.\n";

/// The notices a write of the wiki [`wiki`] makes prints, condensed.
const CONDENSED: &str = "Adopted 2 bare pages (frontmatter added)\nPruned 1 broken link\nAdded 2 new links\nRecreated .wiki/cache/ (derived counts cache)\n";

/// The index of a folder with a row to a page that is gone and with none to
/// the pages it holds.
const NOTES: &str = "---\nname: notes\ndesc: The notes.\n---\n\n# notes\n\n[[_index|..]]\n\n[[notes/gone|gone]]: Gone.\n\n***\n";

/// The stream a test closes before the run writes to it.
#[derive(Debug, Clone, Copy)]
enum Closed {
    /// The run's stdout.
    Stdout,
    /// The run's stderr.
    Stderr,
}

/// Checks that the options are checked in v1's order before the wiki is
/// found, in a write and in a check: an empty `--path`, then `--full` with
/// `--count`.
#[test_case(&[] ; "write")]
#[test_case(&["--check"] ; "check")]
fn the_options_are_checked_in_v1s_order(mode: &[&str]) -> TestResult {
    let sandbox = Sandbox::new()?;
    let run = |args: &[&str]| {
        let mut argv = vec!["update"];
        argv.extend(mode);
        argv.extend(args);
        sandbox.run(&argv)
    };
    assert_snapshot!(run(&["--path", "", "--full", "--count"])?, @"
    ------- stderr -------
    error: Invalid value: --path must not be empty.
    [exit status: 2]
    ");
    assert_snapshot!(run(&["--count", "--full", "--path", "nowhere"])?, @"
    ------- stderr -------
    error: Invalid value: --full and --count are mutually exclusive.
    [exit status: 2]
    ");
    Ok(())
}

/// Checks the files a check would change and its exit code 1, with the
/// notices condensed by default and with `--count`, and each worded as
/// pending under `--full`; then that a write writes them, with the notices
/// worded as done, and that a check and a second write find nothing to
/// change and exit 0.
#[test]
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
    ------- stderr -------
    Would adopt 2 bare pages
    Would prune 1 broken link
    Would add 2 new links

    4 files would change (run without --check to apply).
    [exit status: 1]
    ");
    assert_eq!(check(&["--count"])?.to_string(), check(&[])?.to_string());
    assert_snapshot!(check(&["--full"])?, @"
    Would update: notes/alpha.md
    Would update: notes/beta.md
    Would update: notes/_index.md
    Would update: _index.md
    ------- stderr -------
    Would adopt bare page: notes/alpha.md (would seed title: from its H1)
    Would adopt bare page: notes/beta.md
    Would prune link: [[notes/gone|gone]] from notes/_index.md
    Would add link: [[notes/alpha|alpha]] in notes/_index.md
    Would add link: [[notes/beta|beta]] in notes/_index.md

    4 files would change (run without --check to apply).
    [exit status: 1]
    ");

    assert_snapshot!(sandbox.run(&["update", "--path", &path])?, @"
    ------- stderr -------
    Adopted 2 bare pages (frontmatter added)
    Pruned 1 broken link
    Added 2 new links
    Recreated .wiki/cache/ (derived counts cache)
    Updated 4 files.
    ");
    assert_snapshot!(check(&[])?, @"
    ------- stderr -------
    Nothing to update.
    ");
    assert_snapshot!(sandbox.run(&["update", "--path", &path])?, @"
    ------- stderr -------
    Nothing to update.
    ");
    Ok(())
}

/// Checks that a write under `--full` prints each notice as its description
/// words it, a change as done, with the count of the files it wrote.
#[test]
fn a_write_prints_each_notice_under_full() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    assert_snapshot!(sandbox.run(&["update", "--full", "--path", &path])?, @"
    ------- stderr -------
    Adopted bare page: notes/alpha.md (frontmatter added; title: seeded from its H1)
    Adopted bare page: notes/beta.md (frontmatter added)
    Pruned link: [[notes/gone|gone]] from notes/_index.md
    New link: [[notes/alpha|alpha]] in notes/_index.md
    New link: [[notes/beta|beta]] in notes/_index.md
    Recreated .wiki/cache/ (derived counts cache)
    Updated 4 files.
    ");
    Ok(())
}

/// Checks that a write that fails at one file keeps the files written
/// before it, leaves no temporary file, and prints the run's notices before
/// its error: the root's index cannot be written in a root that cannot be
/// written, after the pages and the folder's index are.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads the files the run wrote"
)]
fn a_write_that_fails_keeps_the_writes_before_it_and_says_them() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    fs::remove_file(root.join(".wiki/settings.json"))?;
    let index = fs::read_to_string(root.join("_index.md"))?;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o555))?;
    let output = sandbox.run(&["update", "--path", &path]);
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755))?;
    let output = output?;
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, "");
    let (notices, error) = output
        .stderr
        .split_once("error: ")
        .ok_or_else(|| anyhow::anyhow!("no error: {}", output.stderr))?;
    assert!(
        notices.ends_with(
            "Restored missing .wiki/settings.json ({} -- all defaults)\nAdopted 2 bare pages (frontmatter added)\nPruned 1 broken link\nAdded 2 new links\n"
        ),
        "{notices}"
    );
    assert!(
        error.starts_with("[Errno 13] Permission denied: '[ROOT]/work/w/._index.md."),
        "{error}"
    );
    assert_eq!(
        fs::read_to_string(root.join(".wiki/settings.json"))?,
        "{}\n"
    );
    assert_eq!(fs::read_to_string(root.join("_index.md"))?, index);
    for page in ["notes/alpha.md", "notes/beta.md", "notes/_index.md"] {
        assert!(
            fs::read_to_string(root.join(page))?.contains("\nupdated: "),
            "{page}"
        );
    }
    assert_eq!(temporary_files(&root)?, Vec::<PathBuf>::new());
    assert!(!root.join(".wiki/cache").exists());
    Ok(())
}

/// Checks that a closed stream leaves the files written and the run's own
/// exit code, 0: a write takes nothing of stdout, so a closed stdout leaves
/// the notices and the count on stderr, and the lines of a closed stderr
/// are dropped, under `--full` too.
#[test_case(Closed::Stdout, false, &[CONDENSED, "Updated 4 files.\n"] ; "stdout")]
#[test_case(Closed::Stderr, false, &[] ; "stderr")]
#[test_case(Closed::Stderr, true, &[] ; "stderr under full")]
fn a_closed_stream_leaves_the_files_written_and_the_exit_code_as_it_is(
    closed: Closed,
    full: bool,
    shown: &[&str],
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let (reader, writer) = io::pipe()?;
    drop(reader);
    let path = root.display().to_string();
    let mut args = vec!["update", "--path", &path];
    if full {
        args.push("--full");
    }
    let mut command = sandbox.command(&args);
    match closed {
        Closed::Stdout => command.stdout(writer).stderr(Stdio::piped()),
        Closed::Stderr => command.stderr(writer).stdout(Stdio::piped()),
    };
    let output = command.output()?;
    assert_eq!(output.status.code(), Some(0));
    let open = match closed {
        Closed::Stdout => output.stderr,
        Closed::Stderr => output.stdout,
    };
    assert_eq!(String::from_utf8(open)?, shown.concat());
    assert!(fs::read(root.join("notes/beta.md"))?.starts_with(b"---\n"));
    Ok(())
}

/// Checks that a signal while the files are written stops the run between
/// two files, every file whole, either as it was or as the run writes it,
/// with no temporary file left, and ends the run by the signal with no
/// count: each signal prints the notices the run holds, less the plan's
/// changes, which the run made only in part. Nothing reaches stdout.
#[test_case("INT", signal::SIGINT ; "sigint")]
#[test_case("TERM", signal::SIGTERM ; "sigterm")]
#[test_case("HUP", signal::SIGHUP ; "sighup")]
#[test_case("QUIT", signal::SIGQUIT ; "sigquit")]
fn a_signal_while_the_files_are_written_leaves_each_file_whole(
    name: &str,
    killed: i32,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = many_pages(&sandbox, "w")?;
    let whole = many_pages(&sandbox, "whole")?;
    let finished = sandbox
        .command(&["update", "--path", &whole.display().to_string()])
        .env("WIKI_FREEZE_TIME", FROZEN)
        .output()?;
    assert!(finished.status.success());
    let folders: Vec<PathBuf> = (0..FOLDERS)
        .map(|folder| root.join(format!("f{folder:02}")))
        .collect();
    let listed = |folder: &PathBuf| fs::metadata(folder).and_then(|metadata| metadata.modified());
    let before = folders.iter().map(listed).collect::<Result<Vec<_>, _>>()?;
    let mut command = sandbox.command(&["update", "--path", &root.display().to_string()]);
    command
        .env("WIKI_FREEZE_TIME", FROZEN)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // A folder's listing changes when its first temporary file is made, and
    // a signal before that file takes its page's place leaves every page
    // bare, so the signal waits for a page that holds its written text.
    let landed = || -> TestResult<bool> {
        for (folder, was) in folders.iter().zip(&before) {
            if listed(folder)? == *was {
                continue;
            }
            for page in 0..PAGES {
                if fs::read(folder.join(format!("p{page:03}.md")))? != BARE.as_bytes() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    };
    let begun = Instant::now();
    let mut run = Spawned::new(command)?;
    while !landed()? {
        anyhow::ensure!(
            begun.elapsed() < signal::DEADLINE,
            "the writes should start"
        );
        thread::sleep(Duration::from_millis(1));
    }
    signal::send(run.child(), name)?;
    let output = run.finish()?;
    assert_eq!(output.status.signal(), Some(killed));
    assert_eq!(String::from_utf8(output.stdout)?, "");
    assert_eq!(
        String::from_utf8(output.stderr)?,
        "warning: WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.\n"
    );
    let mut written = 0;
    let mut kept = 0;
    for folder in 0..FOLDERS {
        for page in 0..PAGES {
            let relative = format!("f{folder:02}/p{page:03}.md");
            let bytes = fs::read(root.join(&relative))?;
            if bytes == BARE.as_bytes() {
                kept += 1;
            } else {
                assert_eq!(bytes, fs::read(whole.join(&relative))?, "{relative}");
                written += 1;
            }
        }
    }
    assert!(written > 0 && kept > 0, "{written} written, {kept} kept");
    assert_eq!(temporary_files(&root)?, Vec::<PathBuf>::new());
    Ok(())
}

/// Checks that under a locale whose encoding is not UTF-8 a write writes
/// the names it derives as UTF-8, and prints them so, where v1 on Linux
/// decodes the file's name in the locale's encoding (D19).
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds and reads those the run wrote"
)]
fn a_write_writes_names_as_utf8_under_any_locale() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    fs::write(root.join("notes/caf\u{e9}.md"), "Text.\n")?;
    let mut command = sandbox.command(&["update", "--full", "--path", &root.display().to_string()]);
    command
        .env("LC_ALL", "en_US.ISO8859-1")
        .env("PYTHONIOENCODING", "latin-1");
    let output = sandbox.observe(command)?;
    assert!(
        output
            .stderr
            .contains("Adopted bare page: notes/caf\u{e9}.md (frontmatter added)\n"),
        "{}",
        output.stderr
    );
    assert!(
        fs::read_to_string(root.join("notes/caf\u{e9}.md"))?.contains("\nname: notes/caf\u{e9}\n")
    );
    assert!(
        fs::read_to_string(root.join("notes/_index.md"))?.contains("[[notes/caf\u{e9}|caf\u{e9}]]")
    );
    Ok(())
}

/// Checks that a wiki in a named zone finds the zone's file in the folder
/// `TZDIR` names, not in one `PYTHONTZPATH` names, and stamps a page with
/// the offset written as RFC 3339 writes it.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds and reads those the run wrote"
)]
fn a_zoned_wiki_stamps_with_the_zone_tzdir_holds() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    fs::write(
        root.join(".wiki/settings.json"),
        "{\"timestamp\": {\"timezone\": \"Test/Zone\"}}\n",
    )?;
    // A zone of TZif data with no transition and one type, five hours and
    // three quarters east of UTC.
    let zones = sandbox.work().join("zones");
    fs::create_dir_all(zones.join("Test"))?;
    let mut zone = b"TZif".to_vec();
    zone.extend([0; 16]);
    for count in [0_u32, 0, 0, 0, 1, 4] {
        zone.extend(count.to_be_bytes());
    }
    zone.extend(20_700_i32.to_be_bytes());
    zone.extend(b"\x00\x00ABC\x00");
    fs::write(zones.join("Test/Zone"), &zone)?;
    let mut command = sandbox.command(&["update", "--path", &path]);
    command.env("PYTHONTZPATH", &zones);
    assert_snapshot!(sandbox.observe(command)?, @"
    ------- stderr -------
    error: Unknown timestamp.timezone 'Test/Zone' in .wiki/settings.json.
    [exit status: 2]
    ");
    let mut command = sandbox.command(&["update", "--path", &path]);
    command.env("TZDIR", &zones).env("WIKI_FREEZE_TIME", FROZEN);
    assert_eq!(sandbox.observe(command)?.status.code(), Some(0));
    assert!(
        fs::read_to_string(root.join("notes/beta.md"))?
            .contains("\ncreated: 2026-03-04T10:51:07+05:45\nupdated: 2026-03-04T10:51:07+05:45\n")
    );
    Ok(())
}

/// Checks that a write of one folder refuses a name that is not UTF-8
/// outside the folder, with exit 2 and a message that names it, before it
/// writes anything, though its walk of the folder does not reach the name
/// (D4).
#[cfg(target_os = "linux")]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds and reads those the run leaves"
)]
fn a_write_of_one_folder_refuses_a_name_that_is_not_utf8_outside_it() -> TestResult {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    fs::create_dir(root.join("other"))?;
    fs::write(root.join(OsStr::from_bytes(b"other/\xff.md")), "Text.\n")?;
    let path = root.display().to_string();
    assert_snapshot!(sandbox.run(&["update", "notes", "--path", &path])?, @r"
    ------- stderr -------
    error: other/\udcff.md: name is not valid UTF-8 at byte 6; rename it in UTF-8, or have git ignore it
    [exit status: 2]
    ");
    assert_eq!(fs::read_to_string(root.join("notes/_index.md"))?, NOTES);
    assert_eq!(fs::read_to_string(root.join("notes/beta.md"))?, "Text.\n");
    assert!(!root.join(".wiki/cache").exists());
    Ok(())
}

/// Checks that a lone notice of a kind that changes no file prints as it
/// is, that two of a kind count into its line, a warning, with the closing
/// hint that says how to list them, which `--quiet` drops, and that the
/// notices print before the error that ends a check.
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
    warning: .wiki/settings.json: unknown key 'bogus' (ignored)
    error: Merge conflict markers in: notes/beta.md; resolve them and rerun.
    [exit status: 2]
    ");
    fs::write(
        root.join(".wiki/settings.json"),
        "{\"naming\": {\"validate\": [\"identifier\"]}}\n",
    )?;
    fs::write(root.join("notes/beta.md"), "x\n")?;
    let counted = check()?;
    assert!(
        counted
            .stderr
            .contains("\nwarning: Skipped 2 invalid names\n")
            && counted
                .stderr
                .contains("\nhint: Run with --full to list each line.\n"),
        "{}",
        counted.stderr
    );
    assert_snapshot!(sandbox.run(&["--quiet", "update", "--path", &path, "notes"])?, @"
    ------- stderr -------
    Adopted 4 bare pages (frontmatter added)
    warning: Skipped 2 invalid names
    Pruned 1 broken link
    Added 2 new links
    Recreated .wiki/cache/ (derived counts cache)
    ");
    Ok(())
}

/// Checks that a signal while `git status` is still running stops the run
/// long before git would end, with nothing on stdout, as v1 is stopped, and
/// ends the run by the signal: either signal prints the notice the run
/// holds.
#[test_case(
    "INT",
    signal::SIGINT,
    "warning: .wiki/settings.json: unknown key 'bogus' (ignored)\n" ;
    "sigint"
)]
#[test_case(
    "TERM",
    signal::SIGTERM,
    "warning: .wiki/settings.json: unknown key 'bogus' (ignored)\n" ;
    "sigterm"
)]
fn a_signal_while_git_status_runs_stops_the_run_as_it_stops_v1(
    name: &str,
    killed: i32,
    stderr: &str,
) -> TestResult {
    let real = git::real_git()?;
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    write(&root.join(".wiki/settings.json"), "{\"bogus\": 1}\n")?;
    sandbox.git(&root, &["init", "-q"])?;
    let bin = sandbox.work().join("bin");
    let started = sandbox.work().join("started");
    git::stand_in(&bin, &real, &started, "status")?;
    let path = root.display().to_string();
    let mut command = sandbox.command(&["update", "--check", "--path", &path]);
    let mut search = bin.into_os_string();
    search.push(":/usr/bin:/bin");
    command
        .env("PATH", search)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let begun = Instant::now();
    let mut run = Spawned::new(command)?;
    while !started.exists() {
        anyhow::ensure!(
            begun.elapsed() < signal::DEADLINE,
            "git status should start"
        );
        thread::sleep(signal::POLL);
    }
    signal::send(run.child(), name)?;
    let output = run.finish()?;
    assert!(begun.elapsed() < signal::DEADLINE, "{:?}", begun.elapsed());
    assert_eq!(output.status.signal(), Some(killed));
    assert_eq!(String::from_utf8(output.stderr)?, stderr);
    assert_eq!(String::from_utf8(output.stdout)?, "");
    Ok(())
}

/// Checks that a second SIGINT, sent while the run gives the `git status`
/// it stops after the first the grace to end, kills git as the process
/// ends, as v1 kills its child on the way out, so no git is left running.
#[test]
fn a_second_signal_leaves_no_git_running() -> TestResult {
    let real = git::real_git()?;
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    sandbox.git(&root, &["init", "-q"])?;
    let bin = sandbox.work().join("bin");
    let started = sandbox.work().join("started");
    git::stand_in(&bin, &real, &started, "status")?;
    let path = root.display().to_string();
    let mut command = sandbox.command(&["update", "--check", "--path", &path]);
    let mut search = bin.into_os_string();
    search.push(":/usr/bin:/bin");
    command
        .env("PATH", search)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let begun = Instant::now();
    let mut run = Spawned::new(command)?;
    while !started.exists() {
        anyhow::ensure!(
            begun.elapsed() < signal::DEADLINE,
            "git status should start"
        );
        thread::sleep(signal::POLL);
    }
    signal::send(run.child(), "INT")?;
    // The second signal comes well inside the grace the run gives git.
    thread::sleep(Duration::from_millis(50));
    signal::send(run.child(), "INT")?;
    run.finish()?;
    let pid = String::from_utf8(fs::read(&started)?)?;
    let pid = pid.strip_suffix('\n').unwrap_or(&pid);
    while signal::alive(pid)? {
        anyhow::ensure!(begun.elapsed() < signal::DEADLINE, "git should be killed");
        thread::sleep(signal::POLL);
    }
    Ok(())
}

/// Checks that SIGINT while the notices of `--full` print stops them at the
/// next line and keeps the count from printing, as v1 meets the signal at
/// its next line: the run ends by the signal with nothing on stdout. The
/// notices are far more than a pipe holds, so the run is still printing
/// them when the signal arrives.
#[test]
fn a_signal_while_the_notices_print_stops_them_and_the_count() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = many_pages(&sandbox, "w")?;
    let path = root.display().to_string();
    let mut command = sandbox.command(&["update", "--full", "--path", &path]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut run = Spawned::new(command)?;
    let mut stderr = BufReader::new(
        run.child()
            .stderr
            .take()
            .ok_or_else(|| anyhow::anyhow!("stderr should be piped"))?,
    );
    let mut first = String::new();
    stderr.read_line(&mut first)?;
    signal::send(run.child(), "INT")?;
    let mut rest = Vec::new();
    stderr.read_to_end(&mut rest)?;
    let rest = String::from_utf8(rest)?;
    let output = run.finish()?;
    assert_eq!(output.status.signal(), Some(signal::SIGINT));
    assert_eq!(String::from_utf8(output.stdout)?, "");
    assert!(!rest.contains("\nUpdated "), "{rest}");
    Ok(())
}

/// Checks that a write past the process's file-size limit fails as v1's
/// does, which ignores SIGXFSZ: the run says its notices, prints the error
/// of the write and exits 2, and leaves no temporary file.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds and reads the page the run leaves"
)]
fn a_write_past_the_file_size_limit_fails_and_leaves_no_temporary_file() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    let big = format!("# big\n\n{}\n", "w".repeat(200 * 1_024));
    fs::write(root.join("big.md"), &big)?;
    // Each block of the limit is 512 bytes or more, so 64 blocks are far
    // below the page. A build for coverage writes its profile at exit,
    // which the limit cuts short, so the profile goes to the working
    // folder, where no merge of the coverage reads it.
    let output = sandbox
        .shell("ulimit -f 64 && exec \"$0\" update --path w")
        .env_remove("LLVM_PROFILE_FILE")
        .output()?;
    assert_eq!(output.status.code(), Some(2));
    // The profile's own failure may follow the run's error.
    let stderr = String::from_utf8(output.stderr)?;
    assert!(
        stderr.contains("Added 1 new link\nerror: [Errno 27] File too large\n"),
        "{stderr}"
    );
    assert_eq!(fs::read_to_string(root.join("big.md"))?, big);
    assert_eq!(temporary_files(&root)?, Vec::<PathBuf>::new());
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

/// Makes a declared wiki at `name` in the sandbox's working folder, whose
/// [`FOLDERS`] folders each hold [`PAGES`] bare pages and no index, and
/// returns its root.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn many_pages(sandbox: &Sandbox, name: &str) -> TestResult<PathBuf> {
    let root = sandbox.work().join(name);
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        "---\nname: w\ndesc: A wiki.\n---\n\n# w\n\n***\n",
    )?;
    for folder in 0..FOLDERS {
        let folder = root.join(format!("f{folder:02}"));
        fs::create_dir(&folder)?;
        for page in 0..PAGES {
            fs::write(folder.join(format!("p{page:03}.md")), BARE)?;
        }
    }
    Ok(root)
}

/// Writes `text` to the file `path` of a tree a test builds.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn write(path: &Path, text: &str) -> TestResult {
    fs::write(path, text)?;
    Ok(())
}

/// Returns each file below `root` whose name opens with a dot, outside the
/// `.wiki` folder: a temporary file a write left.
fn temporary_files(root: &Path) -> TestResult<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_name().as_encoded_bytes().starts_with(b".") {
                if entry.file_name() != ".wiki" {
                    found.push(path);
                }
            } else if entry.file_type()?.is_dir() {
                folders.push(path);
            }
        }
    }
    Ok(found)
}
