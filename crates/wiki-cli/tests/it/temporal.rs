//! Calendar cues in search queries and dated sections.

use serde_json::json;
use test_case::test_case;

use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::retrieval::wiki;

/// Checks that ranking cues cannot admit a revision beyond a historical cutoff.
#[test_case("from 2024-01-01 to 2024-03-31 as of 2024-02-01"; "range and snapshot")]
#[test_case("before 2024-03-01 between January and March 2024"; "strict cutoff and range")]
#[test_case("on March 1, 2024 prior to March 1, 2024"; "ranking day at the cutoff")]
#[test_case("as of 2024-04-01 before 2024-03-01"; "earlier strict cutoff")]
#[test_case("as of 2024-02-01: between January and March 2024"; "colon after cutoff")]
fn historical_cutoffs_apply_across_the_whole_query(cues: &str) -> TestResult {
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
    let query = format!("budget {cues}");
    let mut args = vec!["search", &query, "--current-only", "--temporal-intent"];
    assert_eq!(paths(&document(&sandbox, &args)?), ["original.md"]);
    args.push("--auto-as-of");
    assert_eq!(paths(&document(&sandbox, &args)?), ["original.md"]);
    // An event lower bound leaves the historical cutoff in force.
    args.extend(["--after", "2024-01-01"]);
    assert_eq!(paths(&document(&sandbox, &args)?), ["original.md"]);
    // An explicit version cutoff replaces the inferred one.
    args.extend(["--as-of", "2024-03-15"]);
    assert_eq!(paths(&document(&sandbox, &args)?), ["revision.md"]);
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

/// Checks that a calendar lookup needs no date words in the page text.
#[test_case("2024-02-29", &["leap.md"]; "bare date")]
#[test_case("29-Feb-2024", &["leap.md"]; "hyphenated day first")]
#[test_case("on February-29-2024", &["leap.md"]; "hyphenated month first")]
#[test_case("February 2024", &["leap.md"]; "calendar month")]
#[test_case("yesterday", &["leap.md"]; "relative day")]
#[test_case("in the past week", &["leap.md", "march.md"]; "relative window")]
#[test_case("in the past month", &["leap.md", "march.md"]; "February lookback")]
#[test_case("since 2024-03-01", &["march.md", "april.md"]; "open range")]
#[test_case("before 2024-03-01", &["jan.md", "leap.md"]; "strict cutoff")]
#[test_case("as of yesterday", &["jan.md", "leap.md"]; "inclusive cutoff")]
fn calendar_lookups_use_metadata(query: &str, expected: &[&str]) -> TestResult {
    let sandbox = wiki(&[
        ("jan.md", "---\ndate: 2024-01-31\n---\nBudget.\n"),
        ("leap.md", "---\ndate: 2024-02-29\n---\nBudget.\n"),
        ("march.md", "---\ncreated: 2024-03-01\n---\nBudget.\n"),
        ("april.md", "---\ndate: 2024-04-01\n---\nBudget.\n"),
    ])?;
    let result = document(
        &sandbox,
        &[
            "search",
            query,
            "--reference-date",
            "2024-03-01",
            "--order",
            "chronological",
        ],
    )?;
    assert_eq!(paths(&result), expected);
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

/// Checks that capping calendar candidates preserves the newest hits and breaks ties by path.
#[test]
fn calendar_candidate_limits_keep_the_top_results() -> TestResult {
    let sandbox = wiki(&[
        ("alpha.md", "## 2024-01-01\nEarly.\n## 2024-12-31\nLate.\n"),
        ("beta.md", "## 2024-12-31\nLate.\n"),
        ("gamma.md", "## 2024-12-31\nLate.\n"),
        ("old.md", "## 2024-06-01\nEarlier.\n"),
    ])?;
    let mut args = vec![
        "search",
        "before 2025-01-01",
        "--temporal-intent",
        "--limit",
        "2",
        "--passages",
        "1",
    ];
    let full = document(&sandbox, &args)?;
    assert_eq!(paths(&full), ["alpha.md", "beta.md"]);
    args.extend(["--candidates", "2"]);
    assert_eq!(document(&sandbox, &args)?["results"], full["results"]);
    Ok(())
}

/// Checks that the lookback ranking margin never extends a calendar lookup.
#[test]
fn only_subject_queries_use_the_lookback_margin() -> TestResult {
    let sandbox = wiki(&[
        ("early.md", "## 2024-03-10\nFerry.\n"),
        ("near.md", "## 2024-03-11\nFerry.\n"),
        ("yesterday.md", "## 2024-03-14\nDocked.\n"),
        ("today.md", "## 2024-03-15\nRepaired.\n"),
        ("tomorrow.md", "## 2024-03-16\nDeparted.\n"),
    ])?;
    let search = |query: &str| {
        document(
            &sandbox,
            &["search", query, "--reference-date", "2024-03-15"],
        )
    };
    assert_eq!(
        paths(&search("in the past day")?),
        ["today.md", "yesterday.md"]
    );
    assert_eq!(
        paths(&search("ferry in the past day")?),
        ["near.md", "early.md"]
    );
    Ok(())
}

/// A long session cannot take another page's place in a calendar lookup.
#[test]
fn calendar_results_include_distinct_pages_before_more_sections() -> TestResult {
    let log = "## 2024-03-10\nMaintenance.\n".repeat(5);
    let sandbox = wiki(&[
        ("log.md", &log),
        ("repair.md", "## 2024-03-10\nBroken rudder.\n"),
    ])?;
    let mut args = vec![
        "search",
        "on March 10, 2024",
        "--temporal-intent",
        "--limit",
        "2",
        "--candidates",
        "2",
    ];
    assert_eq!(paths(&document(&sandbox, &args)?), ["log.md", "repair.md"]);
    args.extend(["--after", "2024-03-01"]);
    assert_eq!(paths(&document(&sandbox, &args)?), ["log.md", "repair.md"]);
    Ok(())
}

/// Checks that relative cutoffs use the UTC day of the reference instant.
#[test_case("before yesterday", &["start.md"]; "strict day")]
#[test_case("as of yesterday", &["start.md", "end.md"]; "inclusive day")]
#[test_case("as of the day before yesterday", &["start.md"]; "compound day")]
#[test_case("before last Thursday", &["start.md"]; "weekday")]
#[test_case("up to two days ago", &["start.md"]; "relative count")]
#[test_case("before last month", &["start.md"]; "start of month")]
#[test_case("as of last month", &["start.md", "end.md"]; "end of month")]
fn relative_cutoffs_use_the_reference_day(cue: &str, expected: &[&str]) -> TestResult {
    let sandbox = wiki(&[
        ("start.md", "## 2024-01-31\nBudget proposed.\n"),
        ("end.md", "## 2024-02-29\nBudget approved.\n"),
        ("later.md", "## 2024-03-01\nBudget doubled.\n"),
    ])?;
    let query = format!("budget {cue}");
    let result = document(
        &sandbox,
        &[
            "search",
            &query,
            "--reference-date",
            "2024-02-29T23:30:00-02:00",
            "--order",
            "chronological",
        ],
    )?;
    assert_eq!(paths(&result), expected);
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

/// Checks that an event and its date must belong to the same sentence.
#[test]
fn event_cutoffs_stop_at_sentence_boundaries() -> TestResult {
    let sandbox = wiki(&[
        ("start.md", "## 2024-01-31\nBudget proposed.\n"),
        ("end.md", "## 2024-02-29\nBudget approved.\n"),
    ])?;
    let search = |query: &str| document(&sandbox, &["search", query, "--temporal-intent", "--any"]);
    let event = search("budget before Dr. Lee left on Jan. 31, 2024")?;
    assert_eq!(paths(&event), ["start.md"]);
    let separate = search("budget before the move? Look on Jan. 31, 2024")?;
    assert!(paths(&separate).contains(&"end.md"));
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
