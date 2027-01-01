//! Calendar cues in search queries and dated sections.

use serde_json::json;
use test_case::test_case;

use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::retrieval::wiki;

/// Checks that the earliest cutoff wins across the whole query unless explicitly replaced.
#[test]
fn historical_cutoffs_apply_across_the_whole_query() -> TestResult {
    let sandbox = wiki(&[
        (
            "original.md",
            "---\nmemory_id: first\nevent_date: 2024-01-01\n---\nBudget proposed.\n",
        ),
        (
            "revision.md",
            "---\nsupersedes: first\nevent_date: 2024-03-01\n---\nBudget doubled.\n",
        ),
    ])?;
    let search = |query: &str, options: &[&str]| {
        let args = [
            &["search", query, "--current-only", "--temporal-intent"][..],
            options,
        ]
        .concat();
        document(&sandbox, &args)
    };
    for query in [
        "budget from 2024-01-01 to 2024-03-31 as of 2024-02-01",
        "budget before 2024-03-01 between January and March 2024",
        "budget on March 1, 2024 prior to March 1, 2024",
        "budget as of 2024-04-01 before 2024-03-01",
        "budget as of 2024-02-01: between January and March 2024",
    ] {
        assert_eq!(paths(&search(query, &[])?), ["original.md"], "{query}");
    }

    let inferred = document(
        &sandbox,
        &[
            "search",
            "budget as of the 2024-02-29",
            "--auto-as-of",
            "--current-only",
        ],
    )?;
    assert_eq!(paths(&inferred), ["original.md"]);

    let query = "budget before 2024-03-01";
    let mut options = vec!["--auto-as-of", "--after", "2024-01-01"];
    assert_eq!(paths(&search(query, &options)?), ["original.md"]);
    options.extend(["--as-of", "2024-03-15"]);
    assert_eq!(paths(&search(query, &options)?), ["revision.md"]);
    Ok(())
}

/// Checks that a spaced offset moves both an event and its revision to the next UTC day.
#[test]
fn match_and_search_use_the_same_revision_instant() -> TestResult {
    let sandbox = wiki(&[
        (
            "old.md",
            "---\nmemory_id: original\nevent_date: 2024-03-01\n---\nBudget proposed.\n",
        ),
        (
            "new.md",
            "---\nsupersedes: original\nevent_at: 2024-03-10 23:30:00 -05:00\n---\nBudget approved.\n",
        ),
    ])?;
    let current = |cutoff: &str| {
        document(
            &sandbox,
            &["search", "budget", "--as-of", cutoff, "--current-only"],
        )
    };
    assert_eq!(paths(&current("2024-03-10")?), ["old.md"]);
    assert_eq!(paths(&current("2024-03-11T04:30:00Z")?), ["new.md"]);
    let later = sandbox.run(&["match", "Budget", "--after", "2024-03-11"])?;
    assert!(later.status.success(), "{later}");
    assert_eq!(later.stdout, "new.md\n");
    for (cue, expected) in [("before", "old.md"), ("as of", "new.md")] {
        let query = format!("{cue} 2024-03-10 23:30:00 -05:00");
        let result = document(
            &sandbox,
            &["search", &query, "--temporal-intent", "--current-only"],
        )?;
        assert_eq!(paths(&result), [expected]);
    }
    Ok(())
}

/// Checks that calendar searches use the whole reference day in UTC and distinguish
/// a single day, a month and the endpoints of a date range.
#[test]
fn calendar_lookups_use_metadata() -> TestResult {
    let sandbox = wiki(&[
        ("jan.md", "---\ndate: 2024-01-31\n---\nBudget.\n"),
        ("feb.md", "---\ntitle: Session (2024/02/28)\n---\nBudget.\n"),
        ("leap.md", "---\ndate: 2024-02-29\n---\nBudget.\n"),
        (
            "march.md",
            "---\ncreated: 2024-03-01T18:00:00Z\n---\nBudget.\n",
        ),
        ("april.md", "---\ndate: 2024-04-01\n---\nBudget.\n"),
    ])?;
    for (query, expected) in [
        ("2024-02-29", &["leap.md"][..]),
        ("29-Feb-2024", &["leap.md"]),
        ("on February-29-2024", &["leap.md"]),
        ("yesterday", &["leap.md"]),
        ("February 2024", &["feb.md", "leap.md"]),
        ("from 2024-02-28 to 2024-02-29", &["feb.md", "leap.md"]),
        (
            "between February and March 2024",
            &["feb.md", "leap.md", "march.md"],
        ),
        ("in the past day", &["leap.md", "march.md"]),
        (
            "over the last two weeks",
            &["feb.md", "leap.md", "march.md"],
        ),
        ("in the past month", &["feb.md", "leap.md", "march.md"]),
        (
            "during the past year",
            &["jan.md", "feb.md", "leap.md", "march.md"],
        ),
        ("since 2024-03-01", &["march.md", "april.md"]),
        ("after the 2024-03-01", &["march.md", "april.md"]),
        ("before 2024-03-01", &["jan.md", "feb.md", "leap.md"]),
        (
            "budget before the 2024-02-29 conference",
            &["jan.md", "feb.md"],
        ),
        ("as of yesterday", &["jan.md", "feb.md", "leap.md"]),
        ("budget before last Thursday", &["jan.md", "feb.md"]),
        (
            "budget as of the day before yesterday",
            &["jan.md", "feb.md"],
        ),
        ("budget up to two days ago", &["jan.md", "feb.md"]),
        ("budget before last month", &["jan.md"]),
        ("budget as of last month", &["jan.md", "feb.md", "leap.md"]),
    ] {
        let result = document(
            &sandbox,
            &[
                "search",
                query,
                "--any",
                "--reference-date",
                "2024-02-29T23:30:00-02:00",
                "--order",
                "chronological",
            ],
        )?;
        assert_eq!(paths(&result), expected, "{query}");
    }
    Ok(())
}

/// Checks that reversed ranges and vague periods can still be searched as ordinary text.
#[test]
fn incomplete_calendar_queries_keep_their_words() -> TestResult {
    let sandbox = wiki(&[
        (
            "plan.md",
            "Notes from last summer. We ran trials between December and January 2024.\n\
                     The ferry returned in the past few days.\n",
        ),
        ("log.md", "## 2024-01-31\nRepairs complete.\n"),
    ])?;
    for query in [
        "from last summer",
        "between December and January 2024",
        "in the past few days",
    ] {
        let result = document(
            &sandbox,
            &["search", query, "--reference-date", "2024-02-01"],
        )?;
        assert_eq!(paths(&result), ["plan.md"], "{query}");
    }
    Ok(())
}

/// Checks that a malformed timestamp cannot turn into a dated section at midnight.
#[test]
fn only_complete_dates_supply_section_bounds() -> TestResult {
    let log = "## 🎤 1970-01-01T00:59:59.9999999+01:00.\nBudget proposed.\n\
               ## 1970-01-01T00:60\nBudget revised.\n\
               ## 1970-01-01T00:00+1中\nBudget cut.\n\
               ## 1970-01-01 00:00 -05\nBudget restored.\n\
               ## 91970-01-01 then 1970-01-011\nBudget approved.\n\
               ## Invalid 1970-02-31 then [1970-01-01]\nBudget paid.\n";
    let sandbox = wiki(&[("log.md", log)])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "budget",
            "--before",
            "1970-01-02",
            "--order",
            "chronological",
            "--passages",
            "6",
        ],
    )?;
    let hits = result["results"][0]["passages"]
        .as_array()
        .expect("passages");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0]["event_date"], "1969-12-31");
    assert_eq!(hits[1]["event_date"], "1970-01-01");
    assert_eq!(hits[1]["line_end"], 12);
    Ok(())
}

/// Checks that a weekday matching the date of the session means a full week
/// earlier or later. Incomplete words and ranges must not create dates.
#[test]
fn relative_days_use_the_date_in_the_session_title() -> TestResult {
    // January 31 was a Wednesday. The creation date is the next day.
    let log = "---\ntitle: Session (2024/01/31)\ncreated: 2024-02-01\n---\n\
               Ferry timetable. Repairs came last. Week one began 2–3 weeks ago at Yesterdayé.\n\
               We sailed last Wednesday, a couple of days ago and last Tuesday.\n\
               Return trips this morning, tomorrow and the day after tomorrow.\n\
               Departures next Friday, next Saturday, next Sunday, next Monday and next Wednesday.\n";
    let sandbox = wiki(&[("log.md", log)])?;
    let result = document(&sandbox, &["search", "ferry", "--resolve-dates"])?;
    assert_eq!(
        result["results"][0]["passages"][0]["resolved_dates"],
        json!([
            {"phrase": "last wednesday", "date": "2024-01-24"},
            {"phrase": "a couple of days ago", "date": "2024-01-29"},
            {"phrase": "last tuesday", "date": "2024-01-30"},
            {"phrase": "this morning", "date": "2024-01-31"},
            {"phrase": "tomorrow", "date": "2024-02-01"},
            {"phrase": "day after tomorrow", "date": "2024-02-02"},
            {"phrase": "next friday", "date": "2024-02-02"},
            {"phrase": "next saturday", "date": "2024-02-03"},
            {"phrase": "next sunday", "date": "2024-02-04"},
            {"phrase": "next monday", "date": "2024-02-05"},
            {"phrase": "next wednesday", "date": "2024-02-07"},
        ])
    );
    Ok(())
}

/// Checks that monthly reports all identify the same launch month without inventing a day.
#[test]
fn monthly_reports_resolve_to_the_same_launch_date() -> TestResult {
    let reports = [
        ("January", "one month"),
        ("Feb", "two months"),
        ("March", "three months"),
        ("April", "four months"),
        ("May", "five months"),
        ("Jun.", "six months"),
        ("July", "seven months"),
        ("August", "eight months"),
        ("September", "nine months"),
        ("Oct", "ten months"),
        ("November", "eleven months"),
        ("December", "twelve months"),
    ];
    let mut log = String::new();
    for (month, elapsed) in reports {
        log.push_str(&format!(
            "## {month} 1, 2024\nWe launched {elapsed} ago, last year.\n"
        ));
    }
    let sandbox = wiki(&[("log.md", &log)])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "launched",
            "--resolve-dates",
            "--order",
            "chronological",
            "--passages",
            &reports.len().to_string(),
        ],
    )?;
    let passages = result["results"][0]["passages"]
        .as_array()
        .expect("passages");
    assert_eq!(passages.len(), reports.len());
    for (passage, (_, elapsed)) in passages.iter().zip(reports) {
        assert_eq!(
            passage["resolved_dates"],
            json!([
                {"phrase": format!("{elapsed} ago"), "date": "2023-12"},
                {"phrase": "last year", "date": "2023"},
            ])
        );
    }
    Ok(())
}

/// Checks that a page's opening passage inherits its creation date in both sorts.
#[test]
fn chronological_order_uses_the_first_passage_date() -> TestResult {
    let sandbox = wiki(&[
        (
            "log.md",
            "---\ncreated: 2024-01-01\n---\nFerry docked.\n## 2024-03-01\nFerry departed.\n",
        ),
        (
            "repair.md",
            "---\ncreated: 2024-02-01\n---\nFerry repaired.\n",
        ),
    ])?;
    let result = document(&sandbox, &["search", "ferry", "--order", "chronological"])?;
    assert_eq!(paths(&result), ["log.md", "repair.md"]);
    let passages = &result["results"][0]["passages"];
    assert_eq!(passages[0]["text"], "Ferry docked.");
    assert_eq!(passages[1]["event_date"], "2024-03-01");
    Ok(())
}

/// Checks that a calendar window and explicit bounds also restrict neighboring sections.
#[test]
fn calendar_lookups_intersect_the_active_filters() -> TestResult {
    let sandbox = wiki(&[
        (
            "trip/log.md",
            "---\ntags: [boat]\n---\n## 2024-02-28\nDocked.\n\
             ## 2024-02-29\nSailed.\n## 2024-03-01\nArrived.\n",
        ),
        ("trip/train.md", "## 2024-02-29\nDeparted.\n"),
        (
            "other.md",
            "---\ntags: [boat]\n---\n## 2024-02-29\nDeparted.\n",
        ),
    ])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "since 2024-02-29",
            "trip",
            "--temporal-intent",
            "--before",
            "2024-03-01",
            "--tag",
            "boat",
            "--neighbors",
            "1",
        ],
    )?;
    assert_eq!(paths(&result), ["trip/log.md"]);
    assert_eq!(
        result["results"][0]["passages"][0]["text"],
        "## 2024-02-29\nSailed."
    );
    Ok(())
}

/// Checks that a candidate limit keeps the newest distinct pages and breaks ties by path.
#[test]
fn calendar_candidate_limits_keep_the_top_results() -> TestResult {
    let log = format!(
        "## 2024-01-01\nEarly.\n{}",
        "## 2024-12-31\nLate.\n".repeat(5)
    );
    let sandbox = wiki(&[
        ("alpha.md", &log),
        ("beta.md", "## 2024-12-31\nLate.\n"),
        ("gamma.md", "## 2024-12-31\nLate.\n"),
        ("aardvark.md", "## 2024-06-01\nEarlier.\n"),
    ])?;
    let args = [
        "search",
        "before 2025-01-01",
        "--temporal-intent",
        "--limit",
        "2",
        "--passages",
        "1",
    ];
    let all = document(&sandbox, &args)?;
    let capped = document(&sandbox, &[&args[..], &["--candidates", "2"]].concat())?;
    assert!(all["summary"]["candidates"].as_u64().is_some_and(|n| n > 2));
    assert_eq!(capped["summary"]["candidates"], 2);
    for result in [all, capped] {
        assert_eq!(paths(&result), ["alpha.md", "beta.md"]);
        assert_eq!(
            result["results"][0]["passages"][0]["event_date"],
            "2024-12-31"
        );
    }
    Ok(())
}

/// Checks that a shared date cannot satisfy the subject of an OR query.
#[test_case("avalanche on 2024-02-29"; "exact date")]
#[test_case("avalanche 2024-02-29"; "bare date")]
#[test_case("February 29, 2024 avalanche"; "spelled-out date")]
#[test_case("avalanche yesterday"; "relative day")]
#[test_case("between February 1, 2024 and February 29, 2024 avalanche"; "range")]
#[test_case("avalanche as of February 29,2024"; "cutoff")]
#[test_case("as of 2024-02-29: avalanche"; "colon before subject")]
fn dates_in_headings_do_not_count_as_content_matches(query: &str) -> TestResult {
    let sandbox = wiki(&[
        ("start.md", "## 2024-02-29\nBudget proposed yesterday.\n"),
        (
            "end.md",
            "## Session (February 29, 2024)\nBudget approved.\n",
        ),
    ])?;
    let result = sandbox.run(&["search", query, "--reference-date", "2024-03-01", "--any"])?;
    assert_eq!(result.status.code(), Some(1), "{result}");
    assert_eq!(result.stdout, "");
    assert_eq!(result.stderr, "No matches found.\n");
    Ok(())
}

/// Checks that historical cutoffs require a complete date and a cue in the same sentence.
#[test]
fn historical_cutoffs_ignore_deadlines_and_unrelated_dates() -> TestResult {
    let sandbox = wiki(&[
        ("start.md", "## 2024-01-31\nBudget proposed.\n"),
        ("end.md", "## 2024-02-29\nBudget approved.\n"),
    ])?;
    let search = |query: &str| document(&sandbox, &["search", query, "--temporal-intent", "--any"]);
    let event = search("budget before Dr. Lee left on Jan. 31, 2024")?;
    assert_eq!(paths(&event), ["start.md"]);
    let status = search("budget by the 31st of Jan 2024")?;
    assert_eq!(paths(&status), ["start.md"]);
    for query in [
        "budget before the move? Look on Jan. 31, 2024",
        "Did I finish the budget by January 31, 2024?",
        "budget as of 2024-01-31 00:00 -05",
        "budget as of 2024-01-315",
    ] {
        assert!(paths(&search(query)?).contains(&"end.md"), "{query}");
    }
    Ok(())
}

/// Checks that comments and fences cannot change a nested section's date.
#[test]
fn only_visible_headings_change_the_enclosing_date() -> TestResult {
    let sandbox = wiki(&[(
        "log.md",
        "<!-->\n## Session (1 April, 2024)\n  <!--\n## 2024-01-01\n~~~\n-->\n\
         ### Decision\nBudget doubled yesterday.\n\
         ```md\n<!--\n## 2024-01-02\n```\n\
         ### Approval\nBudget approved.\n",
    )])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "budget",
            "--unit",
            "passage",
            "--passages",
            "2",
            "--with-heading",
            "--resolve-dates",
            "--after",
            "2024-04-01",
        ],
    )?;
    let passages = result["results"][0]["passages"]
        .as_array()
        .expect("passages");
    assert_eq!(passages.len(), 2);
    for passage in passages {
        assert_eq!(passage["event_date"], "2024-04-01");
    }
    let decision = passages
        .iter()
        .find(|p| p["heading"] == "### Decision")
        .expect("decision");
    assert_eq!(decision["heading_line"], 7);
    assert_eq!(
        decision["resolved_dates"],
        json!([{"phrase": "yesterday", "date": "2024-03-31"}])
    );
    let matches = sandbox.run(&["match", "Budget", "--lines", "--after", "2024-04-01"])?;
    assert!(matches.status.success(), "{matches}");
    assert_eq!(
        matches.stdout,
        "log.md:8: Budget doubled yesterday.\n--\nlog.md:14: Budget approved.\n"
    );
    Ok(())
}

/// Checks that `--event-window` strictly filters closed `Between` date ranges
/// (implying `--temporal-intent`) while leaving default `--temporal-intent`
/// soft ranking and non-range queries unchanged.
#[test]
fn event_window_filters_closed_date_ranges_opt_in() -> TestResult {
    let sandbox = wiki(&[
        (
            "early.md",
            "---\nevent_date: '2024-10-01'\n---\nFerry engine overhaul notes.\n",
        ),
        (
            "inside.md",
            "---\nevent_date: '2024-11-15'\n---\nFerry engine inspection notes.\n",
        ),
        (
            "late.md",
            "---\nevent_date: '2025-03-01'\n---\nFerry engine replacement notes.\n",
        ),
    ])?;

    let soft = document(
        &sandbox,
        &[
            "search",
            "ferry engine from 2024-11-01 to 2025-01-21",
            "--temporal-intent",
            "--unit",
            "passage",
        ],
    )?;
    assert_eq!(paths(&soft).len(), 3);

    // Works without explicitly passing --temporal-intent or --unit passage.
    let strict = document(
        &sandbox,
        &[
            "search",
            "ferry engine from 2024-11-01 to 2025-01-21",
            "--event-window",
        ],
    )?;
    assert_eq!(paths(&strict), ["inside.md"]);

    // Supports "between ... and ..." closed range syntax as well.
    let between = document(
        &sandbox,
        &[
            "search",
            "ferry engine between November 1, 2024 and January 21, 2025",
            "--event-window",
        ],
    )?;
    assert_eq!(paths(&between), ["inside.md"]);

    // Intersects with explicit --after/--before bounds; disjoint bounds return no hits.
    let narrowed = document(
        &sandbox,
        &[
            "search",
            "ferry engine from 2024-10-01 to 2025-03-01",
            "--event-window",
            "--after",
            "2024-11-01",
            "--before",
            "2025-01-01",
        ],
    )?;
    assert_eq!(paths(&narrowed), ["inside.md"]);

    let disjoint = sandbox.run(&[
        "search",
        "ferry engine from 2024-11-01 to 2025-01-21",
        "--event-window",
        "--after",
        "2025-02-01",
        "--json",
    ])?;
    assert_eq!(disjoint.status.code(), Some(1), "{disjoint}");

    // Conflicts with --raw at CLI parse time.
    let raw_conflict = sandbox.run(&["search", "ferry", "--event-window", "--raw"])?;
    assert_eq!(raw_conflict.status.code(), Some(2), "{raw_conflict}");

    // Non-range intents (on, after, relative window) and reversed ranges stay un-filtered.
    for (query, extra) in [
        ("ferry engine on 2024-11-15", &[][..]),
        ("ferry engine after 2024-11-01", &[][..]),
        (
            "ferry engine in the past week",
            &["--reference-date", "2024-11-18"][..],
        ),
        // Reversed ranges are left in the query text; --any confirms no window filter was applied.
        ("ferry engine from 2025-01-21 to 2024-11-01", &["--any"][..]),
    ] {
        let args = [&["search", query, "--event-window"][..], extra].concat();
        let doc = document(&sandbox, &args)?;
        assert_eq!(paths(&doc).len(), 3, "{query}");
    }
    Ok(())
}

/// Checks that `--event-window` is purely temporal (does not expand `--turn-budget`
/// on its own), while explicit `--expand-budget` requires `--context-budget` and
/// redistributes spare shared capacity up to `context_budget / matched_pages`
/// without starving lower-ranked pages when zero spare exists.
#[test]
fn event_window_is_purely_temporal_and_expand_budget_redistributes_spare_share() -> TestResult {
    let body = "user: Ferry turbine diagnostics started cleanly across deck one with full sensor telemetry.\n\
                assistant: Logged stage one bearing readings across deck one and auxiliary pump chambers.\n\
                user: Stage two vibration check confirmed steady pressure on starboard shaft and gearbox.\n\
                assistant: Recorded stage two thermal values, exhaust balance, and coolant flow rates.\n\
                user: Stage three final inspection passed without anomalies during full-load harbor trials.\n\
                assistant: Signed off the complete ferry turbine maintenance and certification log today.\n";
    let sandbox = wiki(&[
        (
            "early.md",
            &format!("---\nevent_date: '2024-10-01'\n---\n{body}"),
        ),
        (
            "inside.md",
            &format!("---\nevent_date: '2024-11-15'\n---\n{body}"),
        ),
        (
            "late.md",
            &format!("---\nevent_date: '2025-03-01'\n---\n{body}"),
        ),
    ])?;

    // --expand-budget requires --context-budget at CLI parse time.
    let missing_budget = sandbox.run(&["search", "ferry turbine", "--expand-budget"])?;
    assert_eq!(missing_budget.status.code(), Some(2), "{missing_budget}");

    let page_chars = |doc: &serde_json::Value, path: &str| -> usize {
        doc["results"]
            .as_array()
            .expect("results")
            .iter()
            .find(|hit| hit["path"] == path)
            .expect("expected page")["passages"]
            .as_array()
            .expect("passages")
            .iter()
            .map(|p| p["text"].as_str().expect("text").chars().count())
            .sum()
    };

    // --event-window alone filters dates strictly but keeps --turn-budget at 1x
    // even when --context-budget has ample spare capacity.
    let ew_only = document(
        &sandbox,
        &[
            "search",
            "ferry turbine from 2024-11-01 to 2025-01-21",
            "--event-window",
            "--focused",
            "--turn-budget",
            "120",
            "--context-budget",
            "1000",
        ],
    )?;
    assert_eq!(paths(&ew_only), ["inside.md"]);
    assert!(
        page_chars(&ew_only, "inside.md") <= 120,
        "event-window without --expand-budget must not silently expand turn-budget"
    );

    // Combining --event-window with explicit --expand-budget gives the single
    // narrowed page its full shared allowance (up to 1000 / 1 = 1000 chars).
    let ew_expanded = document(
        &sandbox,
        &[
            "search",
            "ferry turbine from 2024-11-01 to 2025-01-21",
            "--event-window",
            "--expand-budget",
            "--focused",
            "--turn-budget",
            "120",
            "--context-budget",
            "1000",
        ],
    )?;
    assert_eq!(paths(&ew_expanded), ["inside.md"]);
    let full_chars = page_chars(&ew_expanded, "inside.md");
    assert!(
        full_chars > 360 && full_chars <= 1000,
        "expected full share expansion (>360 and <=1000), got {full_chars}"
    );

    // A --context-budget smaller than --turn-budget stays bounded by --context-budget.
    let tiny = document(
        &sandbox,
        &[
            "search",
            "ferry turbine from 2024-11-01 to 2025-01-21",
            "--event-window",
            "--expand-budget",
            "--focused",
            "--turn-budget",
            "120",
            "--context-budget",
            "80",
        ],
    )?;
    assert_eq!(paths(&tiny), ["inside.md"]);
    assert!(page_chars(&tiny, "inside.md") <= 80);

    // With 3 matched pages and zero spare budget (3 * 120 == 360), --expand-budget
    // matches baseline 1x without starving any page.
    let base = document(
        &sandbox,
        &[
            "search",
            "ferry turbine",
            "--focused",
            "--turn-budget",
            "120",
            "--context-budget",
            "360",
        ],
    )?;
    let zero_spare = document(
        &sandbox,
        &[
            "search",
            "ferry turbine",
            "--focused",
            "--turn-budget",
            "120",
            "--context-budget",
            "360",
            "--expand-budget",
        ],
    )?;
    for path in ["early.md", "inside.md", "late.md"] {
        assert_eq!(page_chars(&zero_spare, path), page_chars(&base, path));
    }

    // With 3 matched pages and spare budget (690 -> 230/page), each page expands
    // above 120 while staying within 230 each and 690 combined.
    let with_spare = document(
        &sandbox,
        &[
            "search",
            "ferry turbine",
            "--focused",
            "--turn-budget",
            "120",
            "--context-budget",
            "690",
            "--expand-budget",
        ],
    )?;
    let mut sum = 0;
    for path in ["early.md", "inside.md", "late.md"] {
        let chars = page_chars(&with_spare, path);
        assert!(
            chars > 120 && chars <= 230,
            "expected 120 < chars <= 230 for {path}, got {chars}"
        );
        sum += chars;
    }
    assert!(sum <= 690);
    Ok(())
}
