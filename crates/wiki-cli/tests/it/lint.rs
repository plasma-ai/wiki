//! Tests for the lint report, the changes that clear its findings and
//! failures that must leave no partial report.

use std::fs;
use std::io::Read as _;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Command;
use std::process::Stdio;
use std::thread;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;
use crate::support::spawned::Spawned;
use crate::support::tree::tree;

/// Stamps on files whose generated fields are current.
const STAMPS: &str = "created: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z";

/// Writes the wiki's settings and root index with the given rows and prose.
fn wiki(settings: &str, rows: &str, prose: &str) -> TestResult<Sandbox> {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work().join("wiki");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), settings)?;
    fs::write(
        root.join("_index.md"),
        format!("---\nname: wiki\ndesc: Root.\n{STAMPS}\n---\n\n# wiki\n\n{rows}***\n\n{prose}\n"),
    )?;
    Ok(sandbox)
}

/// Reads a whole report and checks the two counts and the status it promises.
fn report(sandbox: &Sandbox, issues: usize, notes: usize) -> TestResult<Value> {
    let before = tree(&sandbox.work())?;
    let output = sandbox.run(&["lint", "--json"])?;
    assert_eq!(
        output.status.code(),
        Some(i32::from(issues > 0)),
        "{output}"
    );
    assert_eq!(output.stderr, "");
    assert_eq!(tree(&sandbox.work())?, before);
    let report: Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(report["summary"], json!({"issues": issues, "notes": notes}));
    for (key, severity, count) in [("issues", "issue", issues), ("notes", "note", notes)] {
        let rows = report[key].as_array().expect("an array of findings");
        assert_eq!(rows.len(), count, "{report}");
        for row in rows {
            assert_eq!(row["severity"], severity, "{row}");
        }
    }
    Ok(report)
}

/// Checks that invalid option combinations fail before root discovery.
#[test_case(&["--path", "", "--full", "--count", "--json"], "--path must not be empty"; "empty root first")]
#[test_case(&["--full", "--count", "--json"], "--full and --count are mutually exclusive"; "conflicting modes first")]
#[test_case(&["--count", "--json"], "--json cannot combine with --full/--count"; "json and count")]
#[test_case(&["--json", "--full"], "--json cannot combine with --full/--count"; "json and full")]
fn incompatible_modes_are_usage_errors(args: &[&str], reason: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["lint"]);
    command.args(args);
    let output = sandbox.observe(command)?;
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, "");
    assert_eq!(output.stderr, format!("error: Invalid value: {reason}.\n"));
    Ok(())
}

/// Checks that strict lint promotes only stale links, once per file with
/// the first label, and the prose modes count the same findings.
#[test]
fn strict_lint_promotes_stale_links_and_keeps_description_notes() -> TestResult {
    let sandbox = wiki("{}", "[[a|a]]: ...\n\n[[b|b]]: ...\n\n", "See [[lost]].")?;
    let root = sandbox.work().join("wiki");
    for (name, prose) in [("a", "[[lost|first]] and [[lost|again]]."), ("b", "Here.")] {
        fs::write(
            root.join(format!("{name}.md")),
            format!("---\nname: {name}\ndesc: ...\n{STAMPS}\n---\n\n# {name}\n\n{prose}\n"),
        )?;
    }
    let index = |severity: &str| {
        json!({
            "severity": severity, "kind": "link_stale", "path": "_index.md",
            "target": "lost", "text": "_index.md: Stale link [[lost]]"
        })
    };
    let page = |severity: &str| {
        json!({
            "severity": severity, "kind": "link_stale", "path": "a.md",
            "target": "lost|first", "text": "a.md: Stale link [[lost|first]]"
        })
    };
    let a = json!({"severity": "note", "kind": "desc_missing", "path": "a.md", "text": "a.md: Needs desc"});
    let b = json!({"severity": "note", "kind": "desc_missing", "path": "b.md", "text": "b.md: Needs desc"});
    let soft = report(&sandbox, 0, 4)?;
    assert_eq!(soft["notes"], json!([index("note"), a, page("note"), b]));

    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"lint":{"strict":true}}"#,
    )?;
    let strict = report(&sandbox, 2, 2)?;
    assert_eq!(strict["issues"], json!([index("issue"), page("issue")]));
    assert_eq!(strict["notes"], json!([a, b]));

    let issues =
        "_index.md: Stale link [[lost]]\na.md: Stale link [[lost|first]]\n\n2 issues, 2 notes.\n";
    for (args, stdout, stderr) in [
        (
            &["lint"][..],
            issues,
            "2 pages need a desc\nhint: Run with --full to list each note.\n",
        ),
        (&["lint", "--quiet"], issues, "2 pages need a desc\n"),
        (
            &["lint", "--full"],
            issues,
            "a.md: Needs desc\nb.md: Needs desc\n",
        ),
        (&["lint", "--count"], "2 issues, 2 notes.\n", ""),
    ] {
        let output = sandbox.run(args)?;
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(output.stdout, stdout, "{args:?}");
        assert_eq!(output.stderr, stderr, "{args:?}");
    }
    Ok(())
}

/// Checks that unknown settings come before content issues, ineffective
/// settings stay notes and field locations and characters remain typed.
#[test]
fn settings_and_field_findings_keep_their_payloads() -> TestResult {
    let sandbox = wiki(
        r#"{"exclude":{"pattern":["x"],"patterns":[" spaced"]},"lint":{"strict":true}}"#,
        "",
        "Overview.",
    )?;
    let index = sandbox.work().join("wiki/_index.md");
    let text = fs::read_to_string(&index)?;
    fs::write(
        index,
        text.replace("Root.", "\"Root \\frac + \\theta\\x01.\"\ncategory: [a]"),
    )?;
    let report = report(&sandbox, 3, 1)?;
    let issues = &report["issues"];
    assert_eq!(issues[0]["kind"], "unknown_settings_key");
    assert_eq!(issues[0]["path"], ".wiki/settings.json");
    assert_eq!(issues[0]["key"], "exclude.pattern");
    assert_eq!(issues[1]["kind"], "control_character");
    assert_eq!(issues[1]["path"], "_index.md");
    assert_eq!(issues[1]["field"], "desc");
    assert_eq!(issues[1]["line"], 3);
    assert_eq!(
        issues[1]["characters"],
        json!(["U+000C", "U+0009", "U+0001"])
    );
    assert!(
        issues[1]["text"]
            .as_str()
            .expect("diagnostic")
            .contains(r"U+000C (\f), U+0009 (\t), U+0001;")
    );
    assert_eq!(issues[2]["kind"], "nonscalar_field");
    assert_eq!(issues[2]["field"], "category");
    assert_eq!(issues[2]["line"], 4);
    let warning = &report["notes"][0];
    assert_eq!(warning["kind"], "settings_warning");
    assert_eq!(warning["key"], "exclude.patterns");
    assert_eq!(
        warning["reason"],
        "exclude.patterns entry ' spaced' starts or ends with a space (the space is part of the pattern)"
    );
    Ok(())
}

/// Checks that pruning obsolete rows leaves the prose alone and the
/// excluded file is still a live prose target.
#[test]
fn repair_removes_both_bad_rows_but_only_the_missing_page_is_stale() -> TestResult {
    let prose = "See [[gone]] and [[draft]].";
    let sandbox = wiki(
        r#"{"exclude":{"patterns":["draft.md"]}}"#,
        "[[draft|Draft]]: Work.\n\n[[gone|Gone]]: Lost.\n\n[[kept.txt|kept.txt]]: Kept.\n\n",
        prose,
    )?;
    let root = sandbox.work().join("wiki");
    fs::write(root.join("draft.md"), "Do not adopt.\n")?;
    fs::write(root.join("kept.txt"), "Keep.\n")?;
    let before = report(&sandbox, 3, 1)?;
    let issues = &before["issues"];
    assert_eq!(issues[0]["kind"], "requires_update");
    assert_eq!(issues[0]["path"], "_index.md");
    let diff = issues[0]["text"].as_str().expect("a unified diff");
    assert!(diff.contains("    -[[draft|Draft]]: Work."), "{diff}");
    assert!(diff.contains("    -[[gone|Gone]]: Lost."), "{diff}");
    assert_eq!(issues[1]["kind"], "excluded_link_target");
    assert_eq!(issues[1]["path"], "_index.md");
    assert_eq!(issues[1]["target"], "draft");
    assert_eq!(issues[1]["label"], "Draft");
    assert_eq!(issues[1]["pattern"], "draft.md");
    assert_eq!(issues[2]["kind"], "broken_link");
    assert_eq!(issues[2]["path"], "_index.md");
    assert_eq!(issues[2]["target"], "gone");
    assert_eq!(issues[2]["label"], "Gone");
    let stale = json!([{
        "severity": "note", "kind": "link_stale", "path": "_index.md",
        "target": "gone", "text": "_index.md: Stale link [[gone]]"
    }]);
    assert_eq!(before["notes"], stale);

    let mut update = sandbox.command(&["update"]);
    update.env("WIKI_FREEZE_TIME", "2026-02-01T00:00:00Z");
    let output = sandbox.observe(update)?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "");
    assert_eq!(
        fs::read_to_string(root.join("_index.md"))?,
        "---\nname: wiki\ndesc: Root.\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-02-01T00:00:00Z\n---\n\n\
         # wiki\n\n[[kept.txt|kept.txt]]: Kept.\n\n***\n\nSee [[gone]] and [[draft]].\n"
    );
    assert_eq!(fs::read(root.join("draft.md"))?, b"Do not adopt.\n");
    let preview = sandbox.run(&["update", "--check"])?;
    assert!(preview.status.success(), "{preview}");
    assert_eq!(preview.stdout, "");
    assert_eq!(report(&sandbox, 0, 1)?["notes"], stale);
    let output = sandbox.run(&["lint"])?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "No issues found (1 note).\n");
    assert_eq!(output.stderr, "_index.md: Stale link [[gone]]\n");
    Ok(())
}

/// Checks that an optional checkout uses its own indexing policy and a
/// page by stem needs no guest settings, even when the settings are broken.
#[test]
fn a_guest_checkout_is_consulted_only_for_targets_that_need_it() -> TestResult {
    let sandbox = wiki(
        r#"{"lint":{"strict":true},"links":{"external":["../manual","../manual/"]}}"#,
        "",
        r"[[../manual/page]] [[../manual/topics#FAQ\|help]] [[../manuals/x]]",
    )?;
    let absent = report(&sandbox, 1, 1)?;
    assert_eq!(
        absent["notes"],
        json!([{
            "severity": "note", "kind": "link_folder_missing", "folder": "../manual",
            "text": "links.external entry '../manual' names no folder on this machine; links into it are not checked"
        }])
    );
    assert_eq!(absent["issues"][0]["kind"], "outside_link");
    assert_eq!(absent["issues"][0]["target"], "../manuals/x");
    assert_eq!(absent["issues"][0]["folder"], "../manuals");

    let guest = sandbox.work().join("manual");
    fs::create_dir_all(guest.join("topics"))?;
    fs::write(guest.join("topics/_index.md"), "")?;
    let plain = report(&sandbox, 2, 0)?;
    assert_eq!(plain["issues"][0]["kind"], "link_stale");
    assert_eq!(plain["issues"][0]["target"], "../manual/page");
    assert_eq!(plain["issues"][1], absent["issues"][0]);

    fs::write(guest.join("page.md"), "")?;
    fs::create_dir(guest.join(".wiki"))?;
    fs::write(guest.join(".wiki/wiki.py"), "raise SystemExit(1)\n")?;
    let settings = guest.join(".wiki/settings.json");
    fs::write(&settings, r#"{"links":{"external":7}}"#)?;
    let indexed = report(&sandbox, 2, 0)?;
    let folder = &indexed["issues"][0];
    assert_eq!(folder["kind"], "directory_link");
    assert_eq!(folder["path"], "_index.md");
    assert_eq!(folder["target"], "../manual/topics#FAQ");
    assert_eq!(folder["canonical"], "../manual/topics/_index#FAQ");
    assert!(
        folder["text"]
            .as_str()
            .is_some_and(|line| line.ends_with(r"(use [[../manual/topics/_index#FAQ\|help]])"))
    );
    assert_eq!(indexed["issues"][1], absent["issues"][0]);

    fs::write(&settings, r#"{"exclude":{"patterns":["topics/"]}}"#)?;
    assert_eq!(report(&sandbox, 1, 0)?["issues"], absent["issues"]);
    let count = sandbox.run(&["lint", "--count"])?;
    assert_eq!(count.status.code(), Some(1));
    assert_eq!(count.stdout, "1 issue found.\n");
    assert_eq!(count.stderr, "");
    fs::write(&settings, "{")?;
    let index = sandbox.work().join("wiki/_index.md");
    let original = fs::read_to_string(&index)?;
    fs::write(
        &index,
        original.replace(r" [[../manual/topics#FAQ\|help]] [[../manuals/x]]", ""),
    )?;
    let clean = sandbox.run(&["lint"])?;
    assert!(clean.status.success(), "{clean}");
    assert_eq!(clean.stdout, "No issues found.\n");
    assert_eq!(clean.stderr, "");
    fs::write(index, original)?;
    let failed = sandbox.run(&["lint", "--json"])?;
    assert_eq!(failed.status.code(), Some(2));
    assert_eq!(failed.stdout, "");
    assert!(
        failed.stderr.starts_with(
            "error: links.external wiki '../manual': Malformed JSON in .wiki/settings.json"
        ),
        "{failed}"
    );
    Ok(())
}

/// Checks that a planning error wins over link errors. Once the pages
/// are readable, lint keeps notes only up to the first failing link.
#[test_case("1"; "one worker")]
#[test_case("4"; "four workers")]
fn failed_lints_stop_at_the_first_error_in_document_order(threads: &str) -> TestResult {
    let sandbox = wiki(
        r#"{"bogus":1,"links":{"external":["../manual","../other","../gone","../absent"]}}"#,
        "",
        "See [[early]].",
    )?;
    let work = sandbox.work();
    for (guest, settings) in [("manual", r#"{"exclude":1}"#), ("other", "{")] {
        let control = work.join(guest).join(".wiki");
        fs::create_dir_all(&control)?;
        fs::write(control.join("settings.json"), settings)?;
    }
    fs::write(
        work.join("wiki/a.md"),
        "[[before]] [[../manual/topics]] [[after]]",
    )?;
    fs::write(work.join("wiki/z.md"), b"\xff")?;
    fs::write(work.join("wiki/b.md"), b"bad:\xff")?;

    let failed = |args: &[&str], expected: &str| -> TestResult {
        let before = tree(&work)?;
        let mut command = sandbox.command(args);
        command.env("WIKI_THREADS", threads);
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(2), "{output}");
        assert_eq!(output.stdout, "");
        assert_eq!(output.stderr, expected, "{args:?}");
        assert_eq!(tree(&work)?, before);
        Ok(())
    };
    let error = "error: b.md: not valid UTF-8 at byte 4; re-save the file as UTF-8\n";
    let unknown = "warning: .wiki/settings.json: unknown key 'bogus' (ignored)\n";
    let full = format!(
        "{unknown}warning: links.external entry '../gone' names no folder on this machine; links into it are not checked\n\
         warning: links.external entry '../absent' names no folder on this machine; links into it are not checked\n"
    );
    failed(
        &["lint"],
        &format!(
            "{unknown}warning: 2 links.external entries name no folder on this machine; links into them are not checked\n\
             hint: Run with --full to list each note.\n{error}"
        ),
    )?;
    failed(&["lint", "--full"], &format!("{full}{error}"))?;
    failed(&["lint", "--json"], error)?;

    fs::write(work.join("wiki/b.md"), "[[later]] [[../other/miss]]")?;
    fs::write(work.join("wiki/z.md"), "Readable.")?;
    failed(
        &["lint", "--full"],
        &format!(
            "{full}_index.md: Stale link [[early]]\na.md: Stale link [[before]]\n\
             error: links.external wiki '../manual': The exclude block must be a JSON object in .wiki/settings.json.\n"
        ),
    )
}

/// Checks that Git's non-UTF-8 bytes survive in the parsed JSON pattern.
#[test]
fn a_personal_ignore_pattern_preserves_undecodable_bytes() -> TestResult {
    let sandbox = wiki("{}", "", "Overview.")?;
    let root = sandbox.work().join("wiki");
    sandbox.git(&root, &["init", "-q"])?;
    fs::write(
        root.join("secret.md"),
        format!("---\nname: secret\ndesc: Private.\n{STAMPS}\n---\n\n# secret\n"),
    )?;
    fs::create_dir_all(sandbox.home().join(".config/git"))?;
    fs::write(
        sandbox.home().join(".config/git/ignore"),
        b"secret[.\xff]md\n",
    )?;
    let found = report(&sandbox, 1, 1)?;
    assert_eq!(found["issues"][0]["kind"], "requires_update");
    let note = &found["notes"][0];
    assert_eq!(note["kind"], "path_untrackable");
    assert_eq!(note["path"], "secret.md");
    assert_eq!(note["pattern"], r"secret[.\udcff]md");
    assert_eq!(note["line"], 1);
    Ok(())
}

/// Checks that a reader closing after one byte cannot turn a complete
/// issue report into a successful run.
#[test]
fn closing_the_reader_after_a_buffered_report_keeps_exit_one() -> TestResult {
    // Fill more than one stdout buffer but less than a fresh macOS pipe.
    let links: Vec<_> = (0..60).map(|n| format!("[[nowhere{n}]]")).collect();
    let sandbox = wiki(r#"{"lint":{"strict":true}}"#, "", &links.join(" "))?;
    let args = ["lint", "--json"];
    let whole = sandbox.run(&args)?;
    assert_eq!(whole.status.code(), Some(1));
    assert!((8_192..16_000).contains(&whole.stdout.len()));
    let mut command = sandbox.command(&args);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut running = Spawned::new(command)?;
    let mut stdout = running.child().stdout.take().expect("piped stdout");
    let reader = thread::spawn(move || {
        let mut first = [0];
        stdout.read_exact(&mut first).map(|()| first)
    });
    let output = running.finish()?;
    assert_eq!(reader.join().expect("stdout reader")?, *b"{");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    Ok(())
}

/// Checks that interrupting Git leaves the warnings already earned,
/// terminates the probe and gives no report.
#[test_case("INT", libc::SIGINT, &["lint"]; "interrupt")]
#[test_case("TERM", libc::SIGTERM, &["lint", "--full"]; "terminate in full mode")]
fn interrupting_the_attribute_probe_keeps_earlier_warnings(
    name: &str,
    number: i32,
    args: &[&str],
) -> TestResult {
    let sandbox = wiki(r#"{"bogus":1}"#, "", "Overview.")?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    let (mut running, pid) = sandbox.pause_at_git(sandbox.command(args), "check-attr")?;
    signal::send(running.child(), name)?;
    let output = running.finish()?;
    assert_eq!(output.status.signal(), Some(number));
    assert!(!signal::alive(&pid)?);
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr)?,
        "warning: .wiki/settings.json: unknown key 'bogus' (ignored)\n"
    );
    Ok(())
}

/// Checks that a FIFO anywhere Git would read attributes fails promptly.
#[test_case(".gitattributes", "../.gitattributes"; "repository")]
#[test_case("wiki/.gitattributes", ".gitattributes"; "wiki")]
fn the_attribute_probe_refuses_a_fifo(fifo: &str, shown: &str) -> TestResult {
    let sandbox = wiki("{}", "", "Overview.")?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    let made = Command::new("mkfifo")
        .arg(sandbox.work().join(fifo))
        .status()?;
    anyhow::ensure!(made.success(), "mkfifo failed");
    let mut command = sandbox.command(&["lint"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = Spawned::new(command)?.finish()?;
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr)?,
        format!("error: Cannot read {shown} (not a regular file).\n")
    );
    Ok(())
}
