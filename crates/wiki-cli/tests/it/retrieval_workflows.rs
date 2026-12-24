//! Following map citations and recognizing incomplete retrieval results.

use std::fs;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::east_zone;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::retrieval::wiki;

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

/// Checks that all date filters read a wiki's own local stamps as the same UTC instant.
#[test]
fn search_match_and_maps_read_the_stamps_written_by_update() -> TestResult {
    let sandbox = wiki(&[("report.md", "Budget for PROJ-789.\n")])?;
    let root = sandbox.work();
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"timestamp":{"format":"%d.%m.%Y %H:%M:%S","timezone":"East"}}"#,
    )?;
    fs::write(sandbox.home().join("East"), east_zone())?;
    let mut update = sandbox.command(&["update"]);
    update
        .env("TZDIR", sandbox.home())
        .env("WIKI_FREEZE_TIME", "2024-03-31T22:30:00Z");
    let update = sandbox.observe(update)?;
    assert!(update.status.success(), "{update}");
    let page = fs::read_to_string(root.join("report.md"))?;
    assert!(page.contains("created: 01.04.2024 04:15:00\n"), "{page}");

    let run = |args: &[&str]| {
        let mut command = sandbox.command(args);
        command.env("TZDIR", sandbox.home());
        sandbox.observe(command)
    };
    for options in [
        ["--before", "2024-04-01"],
        ["--as-of", "2024-03-31T22:30:00Z"],
        ["--changed-since", "2024-03-31T22:30:00Z"],
    ] {
        let args = [&["search", "budget", "--show-meta", "--json"][..], &options].concat();
        let output = run(&args)?;
        assert!(output.status.success(), "{args:?}: {output}");
        let result: Value = serde_json::from_str(&output.stdout)?;
        let meta = &result["results"][0]["meta"];
        assert_eq!(meta["created_at"], 1_711_924_200_000_000_i64);
        assert_eq!(meta["updated_at"], meta["created_at"]);
    }
    for args in [
        &["match", "Budget", "--before", "2024-04-01"][..],
        &[
            "match",
            "report",
            "--field",
            "name",
            "--before",
            "2024-04-01",
        ],
    ] {
        let matched = run(args)?;
        assert!(matched.status.success(), "{matched}");
        assert_eq!(matched.stdout, "report.md\n");
    }
    let map = run(&[
        "map",
        "--entity",
        "PROJ-789",
        "--before",
        "2024-04-01",
        "--json",
    ])?;
    assert!(map.status.success(), "{map}");
    let result: Value = serde_json::from_str(&map.stdout)?;
    assert_eq!(
        result["entities"][0]["mentions"][0]["event_date"],
        "2024-03-31"
    );

    // The same local stamp is on April 1 when the wiki uses UTC.
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"timestamp":{"format":"%d.%m.%Y %H:%M:%S"}}"#,
    )?;
    let live = sandbox.run(&["search", "budget", "--as-of", "2024-03-31"])?;
    assert_eq!(live.status.code(), Some(1), "{live}");
    Ok(())
}

/// Checks that a timestamp policy change affects live results and leaves saved results intact.
#[test]
fn changing_the_stamp_format_refreshes_unchanged_pages() -> TestResult {
    let sandbox = wiki(&[(
        "report.md",
        "---\ncreated: 2024-03-04T01:00:00Z\n---\nBudget.\n",
    )])?;
    let first = sandbox.run(&["update", "--snapshot"])?;
    assert!(first.status.success(), "{first}");
    let id = first.stdout.strip_suffix('\n').expect("snapshot ID");
    let query = ["search", "budget", "--as-of", "2024-03-31"];
    assert_eq!(paths(&document(&sandbox, &query)?), ["report.md"]);

    // With the day before the month, the same bytes now name April 3.
    fs::write(
        sandbox.work().join(".wiki/settings.json"),
        r#"{"timestamp":{"format":"%Y-%d-%mT%H:%M:%SZ"}}"#,
    )?;
    let live = sandbox.run(&query)?;
    assert_eq!(live.status.code(), Some(1), "{live}");
    let second = sandbox.run(&["update", "--snapshot"])?;
    assert!(second.status.success(), "{second}");
    assert_ne!(second.stdout, first.stdout);
    let saved = document(&sandbox, &[&query[..], &["--snapshot", id]].concat())?;
    assert_eq!(paths(&saved), ["report.md"]);
    Ok(())
}

/// Checks that a successor retires its predecessor only when its first passage is available.
#[test_case("2026-04-10", "2026-01-20", "2026-01-20"; "late creation")]
#[test_case("2026-01-20", "2026-04-10", "2026-01-20"; "late page event")]
#[test_case("2026-01-20", "2026-01-20", "2026-04-10"; "late section")]
fn historical_search_checks_creation_page_and_section_dates(
    created: &str,
    event: &str,
    section: &str,
) -> TestResult {
    let revision = format!(
        "---\nsupersedes: original\ncreated: {created}\nevent_date: {event}\n\
         updated: 2026-05-01\n---\n## {section}\nBudget of 250.\n"
    );
    let sandbox = wiki(&[
        (
            "old.md",
            "---\nmemory_id: original\nevent_date: 2026-01-01\n---\nBudget of 100.\n",
        ),
        ("new.md", &revision),
    ])?;
    let current = |cutoff: &str| {
        document(
            &sandbox,
            &["search", "budget", "--as-of", cutoff, "--current-only"],
        )
    };
    assert_eq!(paths(&current("2026-04-09")?), ["old.md"]);
    assert_eq!(paths(&current("2026-04-10T00:00:00Z")?), ["new.md"]);
    let events = document(
        &sandbox,
        &[
            "search",
            "budget",
            "--unit",
            "passage",
            "--before",
            "2026-02-01",
        ],
    )?;
    assert_eq!(paths(&events).contains(&"new.md"), section == "2026-01-20");
    Ok(())
}
