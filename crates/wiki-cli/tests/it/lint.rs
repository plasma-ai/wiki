//! Tests for `lint` that v1's tests do not hold: the order in which the
//! options are checked, each form of the report with the exit code, the
//! notes that print before an error, and a run that SIGINT or SIGTERM stops
//! while git is still running. Every test of v1's also runs against the
//! binary in the v1 comparison.

use std::fs;
use std::io::Read as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;
use std::thread;
use std::time::Instant;

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::git;
use crate::support::signal;

/// The stale links of the page whose notes make a JSON document longer than
/// the 8 KiB buffer of stdout and shorter than a fresh pipe on macOS.
const STALE_LINKS: usize = 60;

/// The stamps of every file of the test's wiki, which `update` leaves as
/// they are.
const STAMPS: &str = "created: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z";

/// Checks that the options are checked in v1's order before the wiki is
/// found: an empty `--path`, `--full` with `--count`, then `--json` with
/// either.
#[test]
fn the_options_are_checked_in_v1s_order() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["lint", "--path", "", "--full", "--count", "--json"])?, @"
    ------- stderr -------
    error: Invalid value: --path must not be empty.
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["lint", "--json", "--count", "--full", "--path", "nowhere"])?, @"
    ------- stderr -------
    error: Invalid value: --full and --count are mutually exclusive.
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["lint", "--json", "--count", "--path", "nowhere"])?, @"
    ------- stderr -------
    error: Invalid value: --json cannot combine with --full/--count.
    [exit status: 2]
    ");
    let full = sandbox.run(&["lint", "--full", "--json", "--path", "nowhere"])?;
    assert_eq!(
        full.to_string(),
        sandbox
            .run(&["lint", "--json", "--count", "--path", "nowhere"])?
            .to_string()
    );
    Ok(())
}

/// Checks the report of a wiki with issues and notes in each form: the
/// issues and the summary on stdout and exit 1, with the notes condensed
/// by default, with no closing hint under `--quiet`, each printed under
/// `--full`, none under `--count`, and the JSON document under `--json`.
#[test]
fn a_report_holds_the_issues_and_the_notes_in_each_form() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    let lint = |args: &[&str]| {
        let mut argv = vec!["lint", "--path", &path];
        argv.extend(args);
        sandbox.run(&argv)
    };
    assert_snapshot!(lint(&[])?, @"
    notes/beta.md: Escaped wikilinks: likely formatter damage (keep generic markdown formatters off the wiki; see README)
    notes/beta.md: Missing period in desc

    2 issues, 4 notes.
    ------- stderr -------
    2 pages need a desc
    notes/alpha.md: Stale link [[nowhere]]
    notes/gamma.md: CRLF line endings; update will normalize
    hint: Run with --full to list each note.
    [exit status: 1]
    ");
    assert_snapshot!(lint(&["--quiet"])?, @"
    notes/beta.md: Escaped wikilinks: likely formatter damage (keep generic markdown formatters off the wiki; see README)
    notes/beta.md: Missing period in desc

    2 issues, 4 notes.
    ------- stderr -------
    2 pages need a desc
    notes/alpha.md: Stale link [[nowhere]]
    notes/gamma.md: CRLF line endings; update will normalize
    [exit status: 1]
    ");
    assert_snapshot!(lint(&["--full"])?, @"
    notes/beta.md: Escaped wikilinks: likely formatter damage (keep generic markdown formatters off the wiki; see README)
    notes/beta.md: Missing period in desc

    2 issues, 4 notes.
    ------- stderr -------
    notes/alpha.md: Needs desc
    notes/alpha.md: Stale link [[nowhere]]
    notes/gamma.md: CRLF line endings; update will normalize
    notes/gamma.md: Needs desc
    [exit status: 1]
    ");
    assert_snapshot!(lint(&["--count"])?, @"
    2 issues, 4 notes.
    [exit status: 1]
    ");
    assert_snapshot!(lint(&["--json"])?, @r#"
    {
      "issues": [
        {
          "severity": "issue",
          "kind": "escaped_wikilinks",
          "path": "notes/beta.md",
          "text": "notes/beta.md: Escaped wikilinks: likely formatter damage (keep generic markdown formatters off the wiki; see README)"
        },
        {
          "severity": "issue",
          "kind": "missing_period",
          "path": "notes/beta.md",
          "text": "notes/beta.md: Missing period in desc"
        }
      ],
      "notes": [
        {
          "severity": "note",
          "kind": "desc_missing",
          "path": "notes/alpha.md",
          "text": "notes/alpha.md: Needs desc"
        },
        {
          "severity": "note",
          "kind": "link_stale",
          "path": "notes/alpha.md",
          "target": "nowhere",
          "text": "notes/alpha.md: Stale link [[nowhere]]"
        },
        {
          "severity": "note",
          "kind": "crlf_notice",
          "path": "notes/gamma.md",
          "text": "notes/gamma.md: CRLF line endings; update will normalize"
        },
        {
          "severity": "note",
          "kind": "desc_missing",
          "path": "notes/gamma.md",
          "text": "notes/gamma.md: Needs desc"
        }
      ],
      "summary": {
        "issues": 2,
        "notes": 4
      }
    }
    [exit status: 1]
    "#);
    Ok(())
}

/// Checks that a wiki with no issue exits 0, its summary counting the notes
/// where there are some, and its JSON document too, and that a lone note of
/// a kind that repeats prints as it is, with no closing line; and the
/// summary of one issue and no note.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn a_wiki_with_no_issue_exits_0() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    for file in ["notes/alpha.md", "notes/beta.md", "notes/gamma.md"] {
        fs::remove_file(root.join(file))?;
    }
    fs::write(
        root.join("notes/_index.md"),
        format!(
            "---\nname: notes\ndesc: The notes.\n{STAMPS}\n---\n\n# notes\n\n[[_index|..]]\n\n***\n\nSee [[nowhere]].\n"
        ),
    )?;
    assert_snapshot!(sandbox.run(&["lint", "--path", &path, "notes"])?, @"
    No issues found (1 note).
    ------- stderr -------
    notes/_index.md: Stale link [[nowhere]]
    ");
    assert_snapshot!(sandbox.run(&["lint", "--path", &path, "notes", "--json"])?, @r#"
    {
      "issues": [],
      "notes": [
        {
          "severity": "note",
          "kind": "link_stale",
          "path": "notes/_index.md",
          "target": "nowhere",
          "text": "notes/_index.md: Stale link [[nowhere]]"
        }
      ],
      "summary": {
        "issues": 0,
        "notes": 1
      }
    }
    "#);
    fs::write(
        root.join("notes/_index.md"),
        format!(
            "---\nname: notes\ndesc: The notes.\n{STAMPS}\n---\n\n# notes\n\n[[_index|..]]\n\n***\n\nNotes overview.\n"
        ),
    )?;
    assert_snapshot!(sandbox.run(&["lint", "--path", &path, "notes"])?, @"No issues found.");
    fs::write(
        root.join("notes/_index.md"),
        format!(
            "---\nname: notes\ndesc: No period\n{STAMPS}\n---\n\n# notes\n\n[[_index|..]]\n\n***\n\nNotes overview.\n"
        ),
    )?;
    assert_snapshot!(sandbox.run(&["lint", "--path", &path, "notes"])?, @"
    notes/_index.md: Missing period in desc

    1 issue found.
    [exit status: 1]
    ");
    Ok(())
}

/// Checks that each key of the settings file that no setting has is an
/// issue, in the scope of a folder too, and the file's other settings of no
/// effect stay notes.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn an_unknown_settings_key_is_an_issue() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    for file in ["notes/alpha.md", "notes/beta.md", "notes/gamma.md"] {
        fs::remove_file(root.join(file))?;
    }
    fs::write(
        root.join("notes/_index.md"),
        format!(
            "---\nname: notes\ndesc: The notes.\n{STAMPS}\n---\n\n# notes\n\n[[_index|..]]\n\n***\n\nNotes overview.\n"
        ),
    )?;
    fs::write(
        root.join(".wiki/settings.json"),
        "{\"exclude\": {\"pattern\": [\"x\"], \"patterns\": [\" a\"]}, \"bogus\": 1}\n",
    )?;
    assert_snapshot!(sandbox.run(&["lint", "--path", &path, "notes"])?, @"
    .wiki/settings.json: unknown key 'exclude.pattern' (ignored)
    .wiki/settings.json: unknown key 'bogus' (ignored)

    2 issues, 1 note.
    ------- stderr -------
    warning: .wiki/settings.json: exclude.patterns entry ' a' starts or ends with a space (the space is part of the pattern)
    [exit status: 1]
    ");
    assert_snapshot!(sandbox.run(&["lint", "--path", &path, "--json"])?, @r#"
    {
      "issues": [
        {
          "severity": "issue",
          "kind": "unknown_settings_key",
          "path": ".wiki/settings.json",
          "key": "exclude.pattern",
          "text": ".wiki/settings.json: unknown key 'exclude.pattern' (ignored)"
        },
        {
          "severity": "issue",
          "kind": "unknown_settings_key",
          "path": ".wiki/settings.json",
          "key": "bogus",
          "text": ".wiki/settings.json: unknown key 'bogus' (ignored)"
        }
      ],
      "notes": [
        {
          "severity": "note",
          "kind": "settings_warning",
          "path": ".wiki/settings.json",
          "key": "exclude.patterns",
          "reason": "exclude.patterns entry ' a' starts or ends with a space (the space is part of the pattern)",
          "text": ".wiki/settings.json: exclude.patterns entry ' a' starts or ends with a space (the space is part of the pattern)"
        }
      ],
      "summary": {
        "issues": 2,
        "notes": 1
      }
    }
    [exit status: 1]
    "#);
    Ok(())
}

/// Checks that a `--json` report with issues exits 1 when its reader closes
/// stdout after the first byte, as v1's does: v1 writes the document and its
/// newline in one write, so a document too long for the buffer, which a
/// fresh pipe still holds, goes out whole before the reader closes.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn a_report_the_reader_closes_on_still_exits_1() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    let links: Vec<String> = (0..STALE_LINKS)
        .map(|index| format!("[[nowhere{index}]]"))
        .collect();
    fs::write(
        root.join("notes/alpha.md"),
        format!(
            "---\nname: notes/alpha\ndesc: ...\n{STAMPS}\n---\n\n# notes/alpha\n\nSee {}.\n",
            links.join(" ")
        ),
    )?;
    let whole = sandbox.run(&["lint", "--path", &path, "--json"])?;
    assert_eq!(whole.status.code(), Some(1));
    anyhow::ensure!(
        (8_192..16_000).contains(&whole.stdout.len()),
        "a document of {} bytes",
        whole.stdout.len()
    );
    let mut command = sandbox.command(&["lint", "--path", &path, "--json"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("no stdout"))?;
    let mut first = [0; 1];
    stdout.read_exact(&mut first)?;
    drop(stdout);
    let output = child.wait_with_output()?;
    assert_eq!(output.status.code(), Some(1));
    Ok(())
}

/// Checks that a note whose pattern is not UTF-8 is written into the
/// `--json` document with the escape `\udcXX` of each byte that does not
/// decode, and the run exits as its issues say, where v1 holds a surrogate
/// that a UTF-8 locale cannot encode (D17).
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn a_pattern_that_is_not_utf8_is_escaped_in_the_document() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    sandbox.git(&root, &["init", "-q"])?;
    sandbox.git(&root, &["add", "-A"])?;
    sandbox.git(&root, &["commit", "-q", "-m", "wiki"])?;
    fs::write(
        root.join("notes/secret.md"),
        format!("---\nname: notes/secret\ndesc: ...\n{STAMPS}\n---\n\n# notes/secret\n"),
    )?;
    let ignore = sandbox.home().join(".config/git/ignore");
    fs::create_dir_all(sandbox.home().join(".config/git"))?;
    fs::write(&ignore, b"secret[.\xff]md\n")?;
    let output = sandbox.run(&["lint", "--path", &root.display().to_string(), "--json"])?;
    assert_eq!(output.status.code(), Some(1), "{output}");
    assert!(
        output
            .stdout
            .contains(r#"      "pattern": "secret[.\\udcff]md","#),
        "{output}"
    );
    Ok(())
}

/// Checks that the notes print before the error that ends a run, condensed
/// by default, where a kind with a row repeats, and each under `--full`, and
/// none under `--json`, with exit 2.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn the_notes_print_before_the_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    fs::write(
        root.join(".wiki/settings.json"),
        "{\"bogus\": 1, \"exclude\": {\"patterns\": [\" a\"]}, \"links\": {\"external\": [\"../absent\", \"../gone\"]}}\n",
    )?;
    fs::write(root.join("notes/delta.md"), b"\xff\n")?;
    assert_snapshot!(sandbox.run(&["lint", "--path", &path])?, @"
    ------- stderr -------
    warning: .wiki/settings.json: unknown key 'bogus' (ignored)
    warning: .wiki/settings.json: exclude.patterns entry ' a' starts or ends with a space (the space is part of the pattern)
    warning: 2 links.external entries name no folder on this machine; links into them are not checked
    hint: Run with --full to list each note.
    error: notes/delta.md: not valid UTF-8 at byte 0; re-save the file as UTF-8
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["lint", "--path", &path, "--full"])?, @"
    ------- stderr -------
    warning: .wiki/settings.json: unknown key 'bogus' (ignored)
    warning: .wiki/settings.json: exclude.patterns entry ' a' starts or ends with a space (the space is part of the pattern)
    warning: links.external entry '../absent' names no folder on this machine; links into it are not checked
    warning: links.external entry '../gone' names no folder on this machine; links into it are not checked
    error: notes/delta.md: not valid UTF-8 at byte 0; re-save the file as UTF-8
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["lint", "--path", &path, "--json"])?, @"
    ------- stderr -------
    error: notes/delta.md: not valid UTF-8 at byte 0; re-save the file as UTF-8
    [exit status: 2]
    ");
    Ok(())
}

/// Checks that a signal while git is still running stops the run long
/// before git would end, with nothing on stdout, as v1 is stopped: either
/// signal prints the notes the run holds, as v1 does, and ends the run by
/// the signal.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test waits for a file the stand-in `git` writes"
)]
fn a_signal_while_git_runs_stops_the_run_as_it_stops_v1() -> TestResult {
    let real = git::real_git()?;
    for (name, code, signal, stderr) in [
        (
            "INT",
            None,
            Some(signal::SIGINT),
            "warning: .wiki/settings.json: unknown key 'bogus' (ignored)\nwarning: .wiki/settings.json: unknown key 'other' (ignored)\n",
        ),
        (
            "TERM",
            None,
            Some(signal::SIGTERM),
            "warning: .wiki/settings.json: unknown key 'bogus' (ignored)\nwarning: .wiki/settings.json: unknown key 'other' (ignored)\n",
        ),
    ] {
        let sandbox = Sandbox::new()?;
        let root = wiki(&sandbox)?;
        fs::write(
            root.join(".wiki/settings.json"),
            "{\"bogus\": 1, \"other\": 2}\n",
        )?;
        sandbox.git(&root, &["init", "-q"])?;
        let bin = sandbox.work().join("bin");
        let started = sandbox.work().join("started");
        git::stand_in(&bin, &real, &started, "check-attr")?;
        let path = root.display().to_string();
        let mut command = sandbox.command(&["lint", "--path", &path]);
        let mut search = bin.into_os_string();
        search.push(":/usr/bin:/bin");
        command
            .env("PATH", search)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let begun = Instant::now();
        let child = command.spawn()?;
        while !started.exists() {
            anyhow::ensure!(
                begun.elapsed() < signal::DEADLINE,
                "git check-attr should start"
            );
            thread::sleep(signal::POLL);
        }
        signal::send(&child, name)?;
        let output = child.wait_with_output()?;
        assert!(begun.elapsed() < signal::DEADLINE, "{:?}", begun.elapsed());
        assert_eq!(output.status.code(), code, "{name}");
        assert_eq!(output.status.signal(), signal, "{name}");
        assert_eq!(String::from_utf8(output.stderr)?, stderr, "{name}");
        assert_eq!(String::from_utf8(output.stdout)?, "", "{name}");
    }
    Ok(())
}

/// Checks that an attributes file that is a FIFO, at the repository's top
/// or in the wiki's root, fails `lint` at once with v1's words and exit 2:
/// `git check-attr` would read it and wait for a writer.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs `mkfifo` from its own `PATH` in the tree it builds"
)]
fn an_attributes_file_that_is_a_fifo_fails_the_lint() -> TestResult {
    for (fifo, shown) in [
        (".gitattributes", "../.gitattributes"),
        ("w/.gitattributes", ".gitattributes"),
    ] {
        let sandbox = Sandbox::new()?;
        let root = wiki(&sandbox)?;
        sandbox.git(&sandbox.work(), &["init", "-q"])?;
        let made = Command::new("mkfifo")
            .arg(sandbox.work().join(fifo))
            .status()?;
        anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
        let path = root.display().to_string();
        let output = sandbox.run(&["lint", "--path", &path])?;
        assert_eq!(output.status.code(), Some(2), "{output}");
        assert_eq!(
            output.stderr,
            format!("error: Cannot read {shown} (not a regular file).\n"),
            "{output}"
        );
    }
    Ok(())
}

/// Writes a wiki whose files are as `update` leaves them, but for a page
/// whose desc ends in no period and whose prose holds an escaped wikilink,
/// two pages with the placeholder desc, a stale link and a page with CRLF
/// line ends; returns its root.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn wiki(sandbox: &Sandbox) -> TestResult<PathBuf> {
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::create_dir_all(root.join("notes"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        format!(
            "---\nname: w\ndesc: A wiki.\n{STAMPS}\n---\n\n# w\n\n[[notes/_index|notes/]]: The notes.\n\n***\n\nOverview.\n"
        ),
    )?;
    fs::write(
        root.join("notes/_index.md"),
        format!(
            "---\nname: notes\ndesc: The notes.\n{STAMPS}\n---\n\n# notes\n\n[[_index|..]]\n\n[[notes/alpha|alpha]]: ...\n\n[[notes/beta|beta]]: No period\n\n[[notes/gamma|gamma]]: ...\n\n***\n\nNotes overview.\n"
        ),
    )?;
    fs::write(
        root.join("notes/alpha.md"),
        format!(
            "---\nname: notes/alpha\ndesc: ...\n{STAMPS}\n---\n\n# notes/alpha\n\nSee [[nowhere]].\n"
        ),
    )?;
    fs::write(
        root.join("notes/beta.md"),
        format!(
            "---\nname: notes/beta\ndesc: No period\n{STAMPS}\n---\n\n# notes/beta\n\nSee \\[\\[notes/alpha\\]\\].\n"
        ),
    )?;
    let gamma =
        format!("---\nname: notes/gamma\ndesc: ...\n{STAMPS}\n---\n\n# notes/gamma\n\nText.\n");
    fs::write(root.join("notes/gamma.md"), gamma.replace('\n', "\r\n"))?;
    Ok(root)
}
