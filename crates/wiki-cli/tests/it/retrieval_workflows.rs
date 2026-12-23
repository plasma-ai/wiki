//! Following map citations and recognizing incomplete retrieval results.

use std::fs;

use serde_json::Value;
use serde_json::json;

use crate::support::Sandbox;
use crate::support::TestResult;

/// A map distinguishes undated mentions from dated ones and points to readable source lines.
#[test]
fn entity_citations_lead_back_to_the_original_lines() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(root.join("note.md"), "legacy-aggregator\nqueue-worker\n")?;
    fs::write(
        root.join("board.md"),
        "---\nevent_date: '2025-02-01'\n---\nlegacy-aggregator\n",
    )?;

    let map = sandbox.run(&["map", "--entities"])?;
    assert!(map.status.success(), "{map}");
    let rows: Vec<_> = map
        .stdout
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        rows,
        [
            "legacy-aggregator 2 mentions [identifier]",
            "note.md:1",
            "2025-02-01 board.md:4",
            "queue-worker 1 mention [identifier]",
            "note.md:2",
        ]
    );

    let detail = sandbox.run(&["map", "--entity", "legacy-aggregator", "--json"])?;
    assert!(detail.status.success(), "{detail}");
    let document: Value = serde_json::from_str(&detail.stdout)?;
    assert_eq!(
        document["entities"][0]["mentions"],
        json!([
            {"path": "note.md", "line": 1},
            {"path": "board.md", "line": 4, "event_date": "2025-02-01"}
        ])
    );

    let read = sandbox.run(&["read", "--batch", "note.md", "--range", "board.md", "4:4"])?;
    assert!(read.status.success(), "{read}");
    assert_eq!(
        read.stdout,
        "==> note.md <==\nlegacy-aggregator\nqueue-worker\n\n==> board.md:4-4 <==\nlegacy-aggregator\n"
    );
    Ok(())
}

/// A page that becomes unreadable drops out of topic counts and stays visible as a warning.
#[test]
fn rebuilding_drops_stale_topics_without_rewriting_sources() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    let page = root.join("log.md");
    fs::write(root.join("north.md"), "walrus walrus\r\n")?;
    fs::write(root.join("south.md"), "walrus\n")?;
    fs::write(&page, "iceberg\n")?;
    let before = sandbox.run(&["map", "--topics"])?;
    assert!(before.status.success(), "{before}");
    assert!(
        before
            .stdout
            .lines()
            .any(|line| line.starts_with("iceberg ") && line.ends_with("(1 occ, 1 page)")),
        "{before}"
    );

    fs::write(&page, [0xff])?;
    let warning = "warning: Skipping log.md: unreadable, or not valid UTF-8\n";
    let rebuild = sandbox.run(&["update", "--rebuild-retrieval"])?;
    assert!(rebuild.status.success(), "{rebuild}");
    assert_eq!(rebuild.stdout, "");
    assert!(rebuild.stderr.starts_with(warning), "{rebuild}");
    assert_eq!(fs::read(&page)?, [0xff]);
    assert_eq!(fs::read(root.join("north.md"))?, b"walrus walrus\r\n");

    let after = sandbox.run(&["map", "--topics"])?;
    assert!(after.status.success(), "{after}");
    assert_eq!(after.stderr, warning);
    assert_eq!(after.stdout.lines().count(), 1, "{after}");
    assert!(after.stdout.starts_with("walrus "), "{after}");
    assert!(after.stdout.ends_with("(3 occ, 2 pages)\n"), "{after}");
    Ok(())
}

/// A later lookup failure keeps its warning while withholding earlier page data.
#[test]
fn a_failed_batch_reports_the_walk_warning_before_the_missing_entry() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-q"])?;
    fs::write(root.join("note.md"), "source\n")?;
    let mut command = sandbox.command(&["read", "--batch", "note", "missing"]);
    command.env("PATH", "/nonexistent");
    let output = sandbox.observe(command)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert!(
        output
            .stderr
            .starts_with("warning: Gitignore fence unavailable"),
        "{output}"
    );
    assert!(
        output
            .stderr
            .ends_with("error: Wiki entry not found: 'missing'\n"),
        "{output}"
    );
    Ok(())
}
