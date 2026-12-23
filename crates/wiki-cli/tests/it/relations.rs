//! Relationships between search results, neighboring passages and topics.

use std::fs;

use serde_json::json;

use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::retrieval::wiki;

/// Checks that linked pages and shared tickets keep the seed's folder, tag and date filters.
#[test]
fn related_pages_obey_the_same_filters_as_direct_matches() -> TestResult {
    let voyage = "---\ntags: [sea]\nevent_date: '2024-03-10'\n---\n";
    let sandbox = wiki(&[
        (
            "ops/order.md",
            &format!("{voyage}Purchasing a ferry. INC-123 [[invoice]] [[archive]]\n"),
        ),
        ("ops/invoice.md", &format!("{voyage}Paid in full.\n")),
        (
            "ops/crew.md",
            &format!("{voyage}Assign INC-123 to the captain.\n"),
        ),
        (
            "ops/archive.md",
            "---\ntags: [sea]\nevent_date: '2023-03-10'\n---\nINC-123\n",
        ),
        (
            "ops/land.md",
            "---\ntags: [land]\nevent_date: '2024-03-10'\n---\nINC-123\n",
        ),
        ("other.md", &format!("{voyage}INC-123\n")),
    ])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "purchased",
            "ops",
            "--stem",
            "--entities",
            "--after",
            "2024-03-01",
            "--tag",
            "sea",
        ],
    )?;
    assert_eq!(
        paths(&result),
        ["ops/order.md", "ops/invoice.md", "ops/crew.md"]
    );
    Ok(())
}

/// Checks that a short link stops resolving as soon as the target name becomes ambiguous.
#[test]
fn a_new_page_can_make_an_existing_link_ambiguous() -> TestResult {
    let sandbox = wiki(&[
        ("trip.md", "Ferry times in [[schedule]].\n"),
        ("south/schedule.md", "Depart at noon.\n"),
    ])?;
    let search = || document(&sandbox, &["search", "ferry", "--hops", "2"]);
    assert_eq!(paths(&search()?), ["trip.md", "south/schedule.md"]);

    fs::create_dir(sandbox.work().join("north"))?;
    fs::write(
        sandbox.work().join("north/schedule.md"),
        "Depart at dawn.\n",
    )?;
    assert_eq!(paths(&search()?), ["trip.md"]);

    fs::write(
        sandbox.work().join("trip.md"),
        "Ferry times in [[north/schedule]].\n",
    )?;
    assert_eq!(paths(&search()?), ["trip.md", "north/schedule.md"]);
    Ok(())
}

/// Checks that merging and clipping retain dates only for the sections still visible.
#[test]
fn clipped_neighbors_report_only_the_dates_they_include() -> TestResult {
    let first = "## 2024-03-10\nI booked yesterday.";
    let second = "## 2024-03-11\nThe ferry left yesterday.";
    let third = "## 2024-03-12\nAnother ferry arrived today.";
    let excerpt = format!("{first}\n{second}");
    let log = format!("{excerpt}\n{third}");
    let sandbox = wiki(&[("log.md", &log)])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "ferry",
            "--neighbors",
            "2",
            "--resolve-dates",
            "--turn-budget",
            &excerpt.len().to_string(),
        ],
    )?;
    let passages = result["results"][0]["passages"]
        .as_array()
        .expect("passages");
    assert_eq!(passages.len(), 1);
    assert_eq!(passages[0]["text"], excerpt);
    assert_eq!(
        passages[0]["resolved_dates"],
        json!([
            {"phrase": "yesterday", "date": "2024-03-09"},
            {"phrase": "yesterday", "date": "2024-03-10"},
        ])
    );
    Ok(())
}

/// Checks that a line shared by two passages appears once in the text and the topic counts.
#[test]
fn overlapping_passages_count_each_line_once() -> TestResult {
    // Place one sighting near the end of a long run of one-word log entries.
    let log = format!(
        "{}walrus\r\n{}",
        "entry\r\n".repeat(229),
        "entry\r\n".repeat(27)
    );
    let sandbox = wiki(&[
        ("log.md", &log),
        ("north.md", "entry blizzard blizzard\n"),
        ("south.md", "entry harbor\n"),
        ("east.md", "entry harbor\n"),
        ("west.md", "entry harbor\n"),
    ])?;
    let result = document(&sandbox, &["search", "walrus", "--neighbors", "1"])?;
    let passage = &result["results"][0]["passages"][0];
    assert_eq!(passage["text"], log.replace("\r\n", "\n").trim_end());
    let result = document(&sandbox, &["map", "--topics"])?;
    let topics = result["topics"].as_array().expect("topics");
    assert_eq!(topics.len(), 3);
    assert_eq!(topics[0]["term"], "blizzard");
    assert_eq!(topics[1]["term"], "walrus");
    assert_eq!(topics[1]["occurrences"], 1);
    assert_eq!(topics[2]["term"], "harbor");
    assert_eq!(topics[2]["pages"], 3);
    Ok(())
}

/// Checks that adjacent pieces of the same UTF-8 line are rejoined without an extra newline.
#[test]
fn neighbors_restore_a_long_physical_line() -> TestResult {
    let line = format!("ferry {} harbor", "雪".repeat(18_000));
    let sandbox = wiki(&[("log.md", &line)])?;
    let result = document(&sandbox, &["search", "ferry", "--neighbors", "2"])?;
    let passage = &result["results"][0]["passages"][0];
    assert_eq!(passage["text"], line);
    assert_eq!(passage["byte_end"], line.len());
    Ok(())
}

/// Repeated hits on a long page leave room to follow links from shorter pages.
#[test]
fn a_long_log_cannot_crowd_out_links_from_other_matches() -> TestResult {
    let log = "## Entry\nFerry ferry ferry.\n".repeat(12);
    let sandbox = wiki(&[
        ("log.md", &log),
        ("booking.md", "Buy ferry tickets at [[harbor]].\n"),
        ("harbor.md", "The office closes at noon.\n"),
    ])?;
    let search = || {
        document(
            &sandbox,
            &["search", "ferry", "--stem", "--hops", "1", "--limit", "20"],
        )
    };
    let first = search()?;
    assert!(paths(&first).contains(&"harbor.md"), "{first}");
    for day in 1..=10 {
        fs::write(
            sandbox.work().join(format!("trip-{day}.md")),
            format!("Ferry trip {day}.\n"),
        )?;
    }
    let expanded = search()?;
    assert_eq!(
        paths(&expanded)
            .iter()
            .filter(|path| path.starts_with("trip-"))
            .count(),
        10
    );

    let miss = sandbox.run(&["search", "airport", "--facets", "--entities", "--json"])?;
    assert_eq!(miss.status.code(), Some(1), "{miss}");
    assert_eq!(miss.stderr, "No matches found.\n");
    let result = serde_json::from_str(&miss.stdout)?;
    assert!(paths(&result).is_empty());
    Ok(())
}
