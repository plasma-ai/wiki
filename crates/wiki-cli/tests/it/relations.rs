//! Relationships between search results, neighboring passages and topics.

use std::fs;

use serde_json::json;

use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::retrieval::wiki;

/// The overlapping log fixtures end the first passage at its 256-word limit.
const PASSAGE_WORDS: usize = 256;

/// Checks that stemming leaves the tag exact and related pages obey every search filter.
#[test]
fn related_pages_obey_the_same_filters_as_direct_matches() -> TestResult {
    let voyage = "---\ntags: [boats]\nevent_date: '2024-03-10'\n---\n";
    let sandbox = wiki(&[
        (
            "ops/order.md",
            &format!("{voyage}Purchasing a ferry. INC-123 [[ops/invoice]] [[ops/archive]]\n"),
        ),
        ("ops/invoice.md", &format!("{voyage}Paid in full.\n")),
        (
            "ops/crew.md",
            &format!("{voyage}Assign INC-123 to the captain.\n"),
        ),
        (
            "ops/archive.md",
            "---\ntags: [boats]\nevent_date: '2023-03-10'\n---\nINC-123\n",
        ),
        (
            "ops/land.md",
            "---\ntags: [boat]\nevent_date: '2024-03-10'\n---\nPurchasing INC-123\n",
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
            "boats",
        ],
    )?;
    assert_eq!(
        paths(&result),
        ["ops/order.md", "ops/invoice.md", "ops/crew.md"]
    );
    Ok(())
}

/// Checks that even a long, repetitive log leaves room for a second hit and its links.
#[test]
fn a_long_log_cannot_hide_a_link_from_another_match() -> TestResult {
    // More matching entries than fit in the default candidate pool for two pages.
    const ENTRIES: usize = 80;
    let log = "## Entry\nFerry ferry ferry.\n".repeat(ENTRIES);
    let sandbox = wiki(&[
        ("log.md", &log),
        ("booking.md", "Buy ferry tickets at [[harbor]].\n"),
        ("harbor.md", "The office closes at noon.\n"),
    ])?;
    let direct = document(
        &sandbox,
        &["search", "ferry", "--unit", "passage", "--limit", "2"],
    )?;
    assert_eq!(paths(&direct), ["log.md", "booking.md"]);

    let related = document(
        &sandbox,
        &[
            "search",
            "ferry",
            "--stem",
            "--hops",
            "1",
            "--candidates",
            &(ENTRIES + 1).to_string(),
        ],
    )?;
    assert_eq!(paths(&related), ["log.md", "booking.md", "harbor.md"]);
    let hits = &related["results"];
    for key in ["score", "normalized_score"] {
        let direct = hits[1][key].as_f64().expect("direct score");
        let linked = hits[2][key].as_f64().expect("linked score");
        assert!(direct > linked, "{key}: {related}");
    }
    Ok(())
}

/// A link outweighs adjacency, and links from different seeds reinforce each other.
#[test]
fn adjacent_sections_leave_room_for_linked_pages() -> TestResult {
    let sandbox = wiki(&[("statement.md", "Totals.\n")])?;
    let root = sandbox.work();
    // Each log has its own receipt. Two also link to the shared statement.
    let days = 8;
    let pages = 2 * days + 1;
    for day in 1..=days {
        let shared = if day <= 2 { " [[statement]]" } else { "" };
        fs::write(
            root.join(format!("log{day}.md")),
            format!(
                "## Morning\nOpen.\n## Noon\nFerry [[receipt{day}]]{shared}\n## Night\nClose.\n"
            ),
        )?;
        fs::write(root.join(format!("receipt{day}.md")), "Paid.\n")?;
    }
    let result = document(
        &sandbox,
        &[
            "search",
            "ferry",
            "--hops",
            "1",
            "--limit",
            &pages.to_string(),
        ],
    )?;
    let hits = paths(&result);
    assert_eq!(hits.len(), pages, "{hits:?}");
    assert_eq!(hits[days], "statement.md");
    Ok(())
}

/// A link and a ticket on an overlapping line are reachable from either passage.
#[test]
fn overlapping_mentions_expand_both_passages_and_count_once() -> TestResult {
    // All lines have one word except the line with both the link and ticket.
    let receipt_line = PASSAGE_WORDS - 1;
    let log = format!(
        "boarding\r\n{}[[receipt]] INC-123\r\nlanding\r\n",
        "entry\r\n".repeat(receipt_line - 2)
    );
    let sandbox = wiki(&[
        ("log.md", &log),
        ("receipt.md", "Paid.\n"),
        ("ticket.md", "INC-123\n"),
    ])?;
    for query in ["boarding", "landing"] {
        let result = document(&sandbox, &["search", query, "--entities"])?;
        assert_eq!(
            paths(&result),
            ["log.md", "receipt.md", "ticket.md"],
            "{query}"
        );
    }
    let map = document(&sandbox, &["map", "--entity", "INC-123"])?;
    assert_eq!(map["entities"][0]["mentions_count"], 2);
    assert_eq!(
        map["entities"][0]["mentions"],
        json!([{"path": "log.md", "line": receipt_line}, {"path": "ticket.md", "line": 1}])
    );
    Ok(())
}

/// The same eight links in an overlap should not make the adjacent chunk
/// outrank one of their destinations when all eight neighbors would fit.
#[test]
fn overlapping_links_do_not_reinforce_their_own_passage() -> TestResult {
    // The first passage has one opening word, the entries and the eight links.
    let entries = "entry\n".repeat(PASSAGE_WORDS - 1 - 8);
    let log =
        format!("boarding\n{entries}[[a]] [[b]] [[c]] [[d]] [[e]] [[f]] [[g]] [[h]]\nlanding\n");
    let sandbox = wiki(&[("log.md", &log)])?;
    for letter in 'a'..='h' {
        fs::write(sandbox.work().join(format!("{letter}.md")), "Paid.\n")?;
    }
    let result = document(
        &sandbox,
        &["search", "boarding", "--entities", "--limit", "9"],
    )?;
    assert_eq!(
        paths(&result),
        [
            "log.md", "a.md", "b.md", "c.md", "d.md", "e.md", "f.md", "g.md", "h.md"
        ]
    );
    Ok(())
}

/// A split line yields only the links and mentions in the matching part.
#[test]
fn graph_expansion_uses_the_original_bytes_of_long_lines() -> TestResult {
    // Together the inline code and comment push the link past 32 KiB.
    let log = format!(
        "## Log\r\nboarding INC-456 `{0}`<!--{0}--> [[receipt]] INC-123 INC-456 landing\r\n",
        "雪".repeat(6_000)
    );
    let sandbox = wiki(&[
        ("log.md", &log),
        ("receipt.md", "Paid.\n"),
        ("ticket.md", "INC-123\n"),
        ("shared.md", "INC-456\n"),
    ])?;
    let early = document(&sandbox, &["search", "boarding", "--entities"])?;
    assert_eq!(paths(&early), ["log.md", "shared.md"]);
    let late = document(&sandbox, &["search", "landing", "--entities"])?;
    assert_eq!(
        paths(&late),
        ["log.md", "receipt.md", "shared.md", "ticket.md"]
    );
    let map = document(&sandbox, &["map", "--entity", "INC-456"])?;
    assert_eq!(map["entities"][0]["mentions_count"], 2);
    Ok(())
}

/// Checks that a stale link cannot lead to an unrelated page with the same name.
#[test]
fn links_stay_relative_to_the_root_after_a_rename() -> TestResult {
    let sandbox = wiki(&[
        ("south/trip.md", "Ferry times in [[schedule]].\n"),
        ("south/schedule.md", "Depart at noon.\n"),
        ("schedule.md", "Depart at dawn. See [[roster]].\n"),
        ("roster.md", "Call the captain.\n"),
    ])?;
    let query = ["search", "ferry", "--entities", "--hops", "1"];
    let search = || document(&sandbox, &query);
    let first = search()?;
    assert_eq!(paths(&first), ["south/trip.md", "schedule.md"]);
    let crew = document(&sandbox, &["search", "ferry", "--entities", "--hops", "2"])?;
    assert_eq!(paths(&crew), ["south/trip.md", "schedule.md", "roster.md"]);

    let root = sandbox.work();
    fs::rename(root.join("schedule.md"), root.join("timetable.md"))?;
    let stale = search()?;
    assert_eq!(paths(&stale), ["south/trip.md"]);
    let saved = sandbox.run(&["update", "--rebuild-retrieval", "--snapshot"])?;
    assert!(saved.status.success(), "{saved}");
    assert_eq!(search()?, stale);

    fs::rename(root.join("timetable.md"), root.join("schedule.md"))?;
    assert_eq!(search()?, first);
    let id = saved.stdout.strip_suffix('\n').expect("snapshot ID");
    let snapshot = document(&sandbox, &[&query[..], &["--snapshot", id]].concat())?;
    assert_eq!(snapshot, stale);
    Ok(())
}

/// Checks that only complete links in prose contribute graph edges and wikilink mentions.
#[test]
fn links_skip_examples_and_keep_table_aliases() -> TestResult {
    let sandbox = wiki(&[
        (
            "trip.md",
            concat!(
                "Ferry times in `[[inline]]`. <!-- [[hidden]]\n",
                "[[comment]] -->\n",
                "\n    [[indented]]\n\n",
                "~~~text\n[[fenced]]\n~~~\n",
                "<!-- start: no-lint -->\n[[example]]\n<!-- end: no-lint -->\n",
                "| [[south/schedule.md#Early\\|DÉPART]] | [[north/schedule|De\u{301}part]] |\n",
                "[[#local]] [[bad[x]] [[   ]] a-b\n",
                "[[broken\n",
            ),
        ),
        ("south/schedule.md", "Depart at dawn.\n"),
        ("north/schedule.md", "Depart at noon.\n"),
        ("inline.md", "Inline.\n"),
        ("hidden.md", "Hidden.\n"),
        ("comment.md", "Comment.\n"),
        ("indented.md", "Indented.\n"),
        ("fenced.md", "Fenced.\n"),
        ("example.md", "Example.\n"),
        ("broken.md", "Broken.\n"),
    ])?;
    let result = document(&sandbox, &["search", "ferry", "--hops", "1"])?;
    assert_eq!(
        paths(&result),
        ["trip.md", "north/schedule.md", "south/schedule.md"]
    );

    // Both destinations survive, but the alias is one mention in its first spelling.
    let map = document(&sandbox, &["map", "--entities"])?;
    let entities = map["entities"].as_array().expect("entities");
    assert_eq!(entities.len(), 2, "{map}");
    assert_eq!(entities[0]["normalized"], "#local");
    assert_eq!(entities[1]["kind"], "wikilink");
    assert_eq!(entities[1]["normalized"], "départ");
    assert_eq!(entities[1]["display"], "DÉPART");
    assert_eq!(entities[1]["mentions_count"], 1);
    Ok(())
}

/// Checks that only transcript fences supply mentions and a fence inside a comment
/// cannot hide the next link.
#[test]
fn commented_fences_leave_the_next_link_visible() -> TestResult {
    let page = "  <!--\n~~~text\nINC-123\n-->\nFerry [[schedule]]\n\
                ~~~python\nINC-999\n~~~\n\
                ~~~text\nINC-456 for Sarah Chen, alice@example.com or @oncall.\n~~~\n";
    let sandbox = wiki(&[("trip.md", page), ("schedule.md", "Depart at noon.\n")])?;
    let result = document(&sandbox, &["search", "ferry", "--hops", "1"])?;
    assert_eq!(paths(&result), ["trip.md", "schedule.md"]);

    let map = document(&sandbox, &["map", "--entities"])?;
    let entities = map["entities"].as_array().expect("entities");
    assert_eq!(entities.len(), 5, "{map}");
    for (kind, name) in [
        ("ticket", "inc-456"),
        ("email", "alice@example.com"),
        ("handle", "@oncall"),
        ("proper", "sarah chen"),
    ] {
        let entity = entities.iter().find(|e| e["kind"] == kind).expect(kind);
        assert_eq!(entity["normalized"], name);
        assert_eq!(entity["mentions"], json!([{"path": "trip.md", "line": 10}]));
    }
    Ok(())
}

/// Checks that only a plain scalar splits at commas and malformed lists retire no page.
#[test]
fn current_only_follows_whole_revision_ids() -> TestResult {
    let sandbox = wiki(&[
        ("archive.md", "---\nmemory_id: Archive\n---\nBudget.\n"),
        ("old.md", "---\nmemory_id: 'Archive, 2023'\n---\nBudget.\n"),
        ("year.md", "---\nmemory_id: '2023'\n---\nBudget.\n"),
    ])?;
    let all = &["archive.md", "new.md", "old.md", "year.md"][..];
    for (value, expected) in [
        ("Archive, 2023", &["new.md", "old.md"][..]),
        ("'Archive, 2023'", &["archive.md", "new.md", "year.md"]),
        ("[\"Archive, 2023\"]", &["archive.md", "new.md", "year.md"]),
        (
            "\n  - \"Archive,\\u00202023\"\n  - Archive # draft",
            &["new.md", "year.md"],
        ),
        ("[Archive, [2023]]", all),
        ("{name: Archive}", all),
    ] {
        fs::write(
            sandbox.work().join("new.md"),
            format!("---\nsupersedes: {value}\n---\nBudget.\n"),
        )?;
        let result = document(&sandbox, &["search", "budget", "--current-only"])?;
        let mut current = paths(&result);
        current.sort_unstable();
        assert_eq!(current, expected, "{value}");
    }
    Ok(())
}

/// Only a string ID can refer to the version whose name is the word null.
#[test]
fn current_only_ignores_null_revision_ids() -> TestResult {
    let sandbox = wiki(&[
        ("empty.md", "---\nmemory_id: null\n---\nBudget.\n"),
        ("named.md", "---\nmemory_id: 'null'\n---\nBudget.\n"),
    ])?;
    for (value, expected) in [
        ("null", vec!["empty.md", "named.md", "new.md"]),
        ("[null]", vec!["empty.md", "named.md", "new.md"]),
        ("[null, 'null']", vec!["empty.md", "new.md"]),
        ("!!str null", vec!["empty.md", "new.md"]),
    ] {
        fs::write(
            sandbox.work().join("new.md"),
            format!("---\nsupersedes: {value}\n---\nBudget.\n"),
        )?;
        let results = document(&sandbox, &["search", "budget", "--current-only"])?;
        let mut current = paths(&results);
        current.sort_unstable();
        assert_eq!(current, expected, "{value}");
    }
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
    let whole = document(&sandbox, &["search", "left", "--neighbors", "1"])?;
    assert_eq!(whole["results"][0]["passages"][0]["text"], log);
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
    // Put the sighting on the last line of the first passage, shared with the next.
    let log = format!("{}walrus\r\nentry", "entry\r\n".repeat(PASSAGE_WORDS - 1));
    let sandbox = wiki(&[
        ("log.md", &log),
        ("north.md", "entry Télémétrie, télémétrie! the 2024 ça\n"),
        ("south.md", "entry harbor\n"),
        ("east.md", "entry harbor\n"),
        ("west.md", "entry harbor\n"),
    ])?;
    let result = document(&sandbox, &["search", "walrus", "--neighbors", "1"])?;
    let passage = &result["results"][0]["passages"][0];
    assert_eq!(passage["text"], log.replace("\r\n", "\n"));
    let result = document(&sandbox, &["map", "--topics"])?;
    let topics = result["topics"].as_array().expect("topics");
    assert_eq!(topics.len(), 3);
    assert_eq!(topics[0]["term"], "télémétrie");
    assert_eq!(topics[1]["term"], "walrus");
    assert_eq!(topics[1]["occurrences"], 1);
    assert_eq!(topics[2]["term"], "harbor");
    assert_eq!(topics[2]["pages"], 3);
    Ok(())
}

/// Checks that a term across a split stays searchable and the whole UTF-8 line
/// can be recovered without the next dated section.
#[test]
fn neighbors_restore_a_long_physical_line() -> TestResult {
    // Put the middle of the search term on the 32 KiB boundary.
    let prefix = "a".repeat(32 * 1024 - " wal".len());
    let line = format!("{prefix} walrus {}", "色".repeat(20_000));
    let section = format!("## 2026-01-01\r\n{line}");
    let page = format!("\r\n{section}\r\n## 2026-02-01\r\nNext.\n");
    let sandbox = wiki(&[("log.md", &page)])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "walrus",
            "--neighbors",
            "4",
            "--before",
            "2026-02-01",
        ],
    )?;
    let passage = &result["results"][0]["passages"][0];
    assert_eq!(passage["event_date"], "2026-01-01");
    assert_eq!(passage["text"], section.replace("\r\n", "\n"));
    assert_eq!(passage["byte_start"], 2);
    assert_eq!(passage["byte_end"], 2 + section.len());
    Ok(())
}
