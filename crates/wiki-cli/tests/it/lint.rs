//! Tests for `lint` that v1's tests do not hold: the order in which the
//! options are checked, each form of the report with the exit code, and
//! the notes that print before an error. Every test of v1's also runs
//! against the binary through the parity harness.

use std::fs;
use std::path::PathBuf;

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;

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
    Error: Invalid value: --path must not be empty.
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["lint", "--json", "--count", "--full", "--path", "nowhere"])?, @"
    ------- stderr -------
    Error: Invalid value: --full and --count are mutually exclusive.
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["lint", "--json", "--count", "--path", "nowhere"])?, @"
    ------- stderr -------
    Error: Invalid value: --json cannot combine with --full/--count.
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
/// by default, each printed under `--full`, none under `--count`, and the
/// JSON document under `--json`.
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
    Run with --full to list each note.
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

/// Checks that the notes print before the error that ends a run, condensed
/// by default and each under `--full`, and none under `--json`, with exit
/// 2.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn the_notes_print_before_the_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    fs::write(root.join(".wiki/settings.json"), "{\"bogus\": 1}\n")?;
    fs::write(root.join("notes/delta.md"), b"\xff\n")?;
    assert_snapshot!(sandbox.run(&["lint", "--path", &path])?, @"
    ------- stderr -------
    .wiki/settings.json: unknown key 'bogus' (ignored)
    Error: notes/delta.md: not valid UTF-8 at byte 0; re-save the file as UTF-8
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["lint", "--path", &path, "--json"])?, @"
    ------- stderr -------
    Error: notes/delta.md: not valid UTF-8 at byte 0; re-save the file as UTF-8
    [exit status: 2]
    ");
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
