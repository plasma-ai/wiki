//! Date limits and output budgets on search evidence.

use std::fs;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::retrieval::wiki;

/// Checks that a search with no earlier hits never retries with the cutoff day included.
#[test]
fn before_excludes_the_named_day_even_if_it_is_the_only_hit() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("sighting.md"),
        "---\nevent_date: '2024-03-15'\n---\nA walrus surfaced.\n",
    )?;
    let search =
        |query: &str| sandbox.run(&["search", query, "--any", "--temporal-intent", "--json"]);
    let later = search("walrus before 2024-03-16")?;
    assert!(later.status.success(), "{later}");
    let same_day = search("walrus before 2024-03-15")?;
    assert_eq!(same_day.status.code(), Some(1), "{same_day}");
    assert_eq!(same_day.stderr, "No matches found.\n");
    let document: Value = serde_json::from_str(&same_day.stdout)?;
    assert_eq!(document["results"], json!([]));
    Ok(())
}

/// Checks that only eligible matches count toward the passage limit or appear in snippets.
#[test_case(&[]; "classic snippet")]
#[test_case(&["--passages", "1"]; "highest ranked passage")]
#[test_case(&["--section"]; "section with a later subheading")]
fn an_eligible_page_can_still_have_ineligible_sections(options: &[&str]) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("log.md"),
        "---\nevent_date: '2024-03-05'\ntags: [trip]\n---\n\
         ## [2024-03-10] Crossing\nThe boat docked.\n\
         ### [2024-04-01] Iceberg\nThe boat turned back. The ferry and boat are delayed.\n",
    )?;
    let search = |query: &[&str]| {
        let mut command = sandbox.command(&["search", "--before", "2024-03-15", "--json"]);
        command.args(query).args(options);
        sandbox.observe(command)
    };
    // Neither a page tag nor a match for just one term can satisfy the query.
    for query in [
        &["iceberg"][..],
        &["ferry", "--tag", "trip"],
        &["boat ferry"],
    ] {
        let late = search(query)?;
        assert_eq!(late.status.code(), Some(1), "{query:?}: {late}");
        let document: Value = serde_json::from_str(&late.stdout)?;
        assert_eq!(document["results"], json!([]));
    }

    let earlier = search(&["boat", "--tag", "trip"])?;
    assert!(earlier.status.success(), "{earlier}");
    let document: Value = serde_json::from_str(&earlier.stdout)?;
    let hit = &document["results"][0];
    let text = if options.is_empty() {
        &hit["snippet"]
    } else {
        &hit["passages"][0]["text"]
    };
    assert!(text.as_str().expect("text").contains("docked"), "{text}");
    assert!(!earlier.stdout.contains("Iceberg"), "{earlier}");
    assert!(!earlier.stdout.contains("delayed"), "{earlier}");
    Ok(())
}

/// Checks that a stale page counts against the candidate cap but cannot fill a result slot.
#[test]
fn page_evidence_skips_stale_hits_before_applying_the_limit() -> TestResult {
    let sandbox = wiki(&[("first.md", "apricot\n"), ("second.md", "apricot\n")])?;
    let args = ["search", "apricot", "--passages", "1", "--limit", "1"];
    assert_eq!(paths(&document(&sandbox, &args)?), ["first.md"]);
    fs::write(sandbox.work().join("first.md"), [0xff])?;

    let mut command = sandbox.command(&args);
    command.arg("--json");
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    let report: Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(paths(&report), ["second.md"]);
    assert_eq!(report["summary"]["candidates"], 2);

    let mut command = sandbox.command(&args);
    command.args(["--json", "--candidates", "1"]);
    let output = sandbox.observe(command)?;
    assert_eq!(output.status.code(), Some(1), "{output}");
    let report: Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(report["results"], json!([]));
    assert_eq!(report["summary"]["candidates"], 1);
    Ok(())
}

/// Checks that a stale leader cannot set the score floor and ties at the floor survive.
#[test]
fn the_score_floor_uses_the_best_readable_page() -> TestResult {
    let sandbox = wiki(&[
        ("first.md", "---\ntitle: Apricot\n---\napricot\n"),
        ("second.md", "apricot\n"),
        ("third.md", "apricot\n"),
        ("fourth.md", "The orchard has one apricot tree.\n"),
    ])?;
    let args = ["search", "apricot", "--passages", "1", "--min-score", "1"];
    assert_eq!(paths(&document(&sandbox, &args)?), ["first.md"]);
    fs::write(sandbox.work().join("first.md"), [0xff])?;

    let mut command = sandbox.command(&args);
    command.arg("--json");
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    let report: Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(paths(&report), ["second.md", "third.md"]);
    assert_eq!(report["summary"]["candidates"], 4);
    Ok(())
}

/// Checks that covering more terms can lift a later page above the score floor.
#[test_case("--any"; "any term")]
#[test_case("--relaxed"; "relaxed fallback")]
fn a_partial_match_below_the_floor_does_not_end_the_search(mode: &str) -> TestResult {
    let sandbox = wiki(&[
        ("partial.md", "---\ntitle: Ferry\n---\nFerry.\n"),
        ("both.md", "Ferry harbor opens.\n"),
        ("other.md", "Harbor ticket sales.\n"),
    ])?;
    let args = ["search", "the ferry harbor", mode, "--passages", "1"];
    let report = document(&sandbox, &args)?;
    assert_eq!(paths(&report), ["partial.md", "both.md", "other.md"]);
    let filtered = document(&sandbox, &[&args[..], &["--min-score", "0.9"]].concat())?;
    assert_eq!(filtered["results"], json!([report["results"][1]]));
    assert_eq!(filtered["summary"]["candidates"], 3);
    Ok(())
}

/// Checks that date filtering exhausts strict matches before relaxing the query.
#[test]
fn dated_search_keeps_looking_for_an_eligible_page() -> TestResult {
    let sandbox = wiki(&[
        (
            "early.md",
            "## 2024-01-05\nThe ferry leaves the harbor at noon.\n",
        ),
        ("partial.md", "## 2024-01-05\nferry\n"),
    ])?;
    for i in 0..100 {
        fs::write(
            sandbox.work().join(format!("late{i}.md")),
            "## 2024-04-01\nferry harbor\n",
        )?;
    }
    let args = [
        "search",
        "ferry harbor",
        "--before",
        "2024-02-01",
        "--limit",
        "1",
    ];
    let mut capped = sandbox.command(&args);
    capped.args(["--candidates", "10"]);
    let output = sandbox.observe(capped)?;
    assert_eq!(output.status.code(), Some(1), "{output}");

    let plain = document(&sandbox, &args)?;
    assert_eq!(paths(&plain), ["early.md"]);
    let relaxed = [&args[..], &["--relaxed", "--show-meta"]].concat();
    let report = document(&sandbox, &[&relaxed[..], &["--min-score", "1"]].concat())?;
    assert_eq!(paths(&report), ["early.md"]);
    assert_eq!(report["summary"]["mode"], "all");
    assert_eq!(report["results"][0]["score"], plain["results"][0]["score"]);

    fs::remove_file(sandbox.work().join("early.md"))?;
    let report = document(&sandbox, &relaxed)?;
    assert_eq!(paths(&report), ["partial.md"]);
    assert_eq!(report["summary"]["mode"], "any");
    Ok(())
}

/// Checks that negation sees only eligible text while tag and folder still restrict the page.
#[test]
fn dated_raw_queries_evaluate_the_entire_expression_on_eligible_fields() -> TestResult {
    let sandbox = wiki(&[
        (
            "trips/log.md",
            "---\ntitle: Cancelled\nevent_date: 2024-03-01\ntags: [trip]\n---\n\
             ## 2024-01-01\nThe ferry departs at noon.\n\
             ## 2024-03-01\nDelayed.\n",
        ),
        ("trips/other.md", "## 2024-01-01\nferry\n"),
        (
            "trips/late.md",
            "---\ntags: [trip]\n---\n## 2024-01-01\nferry delayed\n",
        ),
        ("trips.md", "---\ntags: [trip]\n---\n## 2024-01-01\nferry\n"),
    ])?;
    let args = [
        "search",
        "body:ferry NOT (title:cancelled OR delayed)",
        "trips",
        "--raw",
        "--tag",
        "trip",
        "--before",
        "2024-02-01",
    ];
    let plain = document(&sandbox, &args)?;
    assert_eq!(paths(&plain), ["trips/log.md"]);
    let report = document(&sandbox, &[&args[..], &["--passages", "1"]].concat())?;
    assert_eq!(paths(&report), ["trips/log.md"]);
    let hit = &report["results"][0]["passages"][0];
    assert!(hit["text"].as_str().expect("text").contains("departs"));
    assert_eq!(hit["event_date"], "2024-01-01");
    Ok(())
}

/// Checks that coverage uses matching fields independently of the rendered excerpt.
#[test_case(&["ferry"], "---\ntitle: Ferry\n---\nEasy travel.\n"; "title")]
#[test_case(&["ferry harbor"], "The ferry sails to the harbor.\n"; "short snippet")]
#[test_case(&["cafe"], "Café on the pier.\n"; "tokenizer folds accents")]
#[test_case(&["ferry & harbor", "--any"], "Ferry at the harbor.\n"; "punctuation has no tokens")]
#[test_case(&["the —", "--any"], "The ferry.\n"; "only a stopword has tokens")]
#[test_case(
    &["cafe harb", "--any", "--prefix"],
    "---\ntitle: Café\n---\nVisit the harbor.\n";
    "any term across title and body"
)]
fn rendering_does_not_change_score_eligibility(query: &[&str], source: &str) -> TestResult {
    let sandbox = wiki(&[("log.md", source)])?;
    let args = [&["search"][..], query, &["--snippet-tokens", "1"]].concat();
    let plain = document(&sandbox, &args)?;
    let args = [&args[..], &["--min-score", "1"]].concat();
    let filtered = document(&sandbox, &args)?;
    assert_eq!(filtered, plain);
    for options in [
        &["--show-meta"][..],
        &["--with-heading"],
        &["--max-bytes", "5000"],
    ] {
        let report = document(&sandbox, &[&args[..], options].concat())?;
        assert_eq!(paths(&report), ["log.md"]);
        let hit = &report["results"][0];
        assert_eq!(hit["score"], plain["results"][0]["score"]);
        assert_eq!(hit["normalized_score"], 1.0);
    }
    Ok(())
}

/// Checks that a tag cannot supply missing query tokens or inflate the score.
#[test_case("& —"; "no query tokens")]
#[test_case("ferry \u{e000}"; "unicode61 indexes private use characters")]
fn a_tag_cannot_make_an_incomplete_match_score_one(query: &str) -> TestResult {
    let sandbox = wiki(&[("log.md", "---\ntags: [trip]\n---\nFerry & harbor.\n")])?;
    let output = sandbox.run(&[
        "search",
        query,
        "--any",
        "--min-score",
        "1",
        "--tag",
        "trip",
        "--show-meta",
        "--json",
    ])?;
    assert_eq!(output.status.code(), Some(1), "{output}");
    let report: Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(report["results"], json!([]));
    Ok(())
}

/// Checks that a folder name contributes no evidence for an any-term match.
#[test]
fn a_folder_name_does_not_raise_the_relevance_score() -> TestResult {
    let sandbox = wiki(&[("harbor/log.md", "The ferry is running.\n")])?;
    for options in [&[][..], &["--show-meta"]] {
        let mut command = sandbox.command(&["search", "ferry harbor", "--any", "--min-score", "1"]);
        command.args(options);
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(1), "{output}");
    }
    Ok(())
}

/// Checks that embedded NULs cannot move a match across a heading or into a UTF-8 character.
#[test_case("seahorse", &["--section"]; "page")]
#[test_case("seahorse", &["--section", "--after", "2024-01-01"]; "dated projection")]
#[test_case("seahorse", &["--unit", "passage"]; "passage")]
#[test_case("seahorses", &["--stem"]; "stemmed passage")]
fn nul_bytes_preserve_the_source_of_a_match(query: &str, options: &[&str]) -> TestResult {
    let section = "## 2024-03-10\r\npreamble\0雪雪雪 seahorse";
    let source = format!("## 2024-01-01\r\nWrong\0 section.\r\n{section}\r\n");
    let sandbox = Sandbox::wiki()?;
    let args = [&["search", query, "--max-bytes", "1000"][..], options].concat();
    for prefix in ["", "More notes.\r\n"] {
        let page = format!("{prefix}{source}");
        fs::write(sandbox.work().join("log.md"), &page)?;
        let result = document(&sandbox, &args)?;
        let hit = &result["results"][0]["passages"][0];
        assert_eq!(hit["event_date"], "2024-03-10");
        assert_eq!(hit["text"], section.replace("\r\n", "\n"));
        let start = usize::try_from(hit["byte_start"].as_u64().expect("byte_start"))?;
        let end = usize::try_from(hit["byte_end"].as_u64().expect("byte_end"))?;
        assert_eq!(&page[start..end], section);
    }
    Ok(())
}

/// Checks that repeated heading matches cite the original heading once, even in a snapshot.
#[test]
fn a_heading_match_cites_its_own_line_across_chunks() -> TestResult {
    let heading = "  ##\t2024-03-10 \0雪 Ferry  ";
    let padding = "padding ".repeat(175);
    let source =
        format!("雪\r\n{heading}\r\n{padding}\r\n\r\nuser: What time?\r\nassistant: Noon.");
    let sandbox = wiki(&[("log.md", &source)])?;
    let mixed = document(&sandbox, &["search", "ferry noon", "--unit", "passage"])?;
    let hit = &mixed["results"][0]["passages"][0];
    assert_eq!(hit["text"], "user: What time?\nassistant: Noon.");

    let check = |args: &[&str]| -> TestResult {
        let result = document(&sandbox, args)?;
        let hits = result["results"][0]["passages"]
            .as_array()
            .expect("passages");
        assert_eq!(hits.len(), 1, "{args:?}");
        let hit = &hits[0];
        assert_eq!(hit["match_field"], "heading");
        assert_eq!(hit["event_date"], "2024-03-10");
        assert_eq!(hit["text"], heading);
        assert_eq!(hit["line_start"], 2);
        assert_eq!(hit["line_end"], 2);
        let start = usize::try_from(hit["byte_start"].as_u64().expect("byte_start"))?;
        let end = usize::try_from(hit["byte_end"].as_u64().expect("byte_end"))?;
        assert_eq!(&source[start..end], heading);
        Ok(())
    };
    check(&["search", "ferry", "--unit", "passage"])?;
    check(&["search", "ferry", "--conversation", "--passages", "1"])?;

    let saved = sandbox.run(&["update", "--snapshot"])?;
    let id = saved.stdout.strip_suffix('\n').expect("snapshot ID");
    fs::remove_file(sandbox.work().join("log.md"))?;
    check(&[
        "search",
        "heading:ferry",
        "--raw",
        "--snapshot",
        id,
        "--neighbors",
        "1",
    ])
}

/// Checks that a heading repeated across chunks takes only one passage slot.
#[test]
fn repeated_heading_matches_leave_room_for_another_session() -> TestResult {
    let notes = "Meeting minutes. ".repeat(100);
    let log =
        format!("## 2024-02-01 Budget\n{notes}\n\nApproved.\n## 2024-01-01 Budget\n{notes}\n");
    let sandbox = wiki(&[("log.md", &log)])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "budget",
            "--as-of",
            "2024-03-01",
            "--order",
            "chronological",
            "--passages",
            "2",
        ],
    )?;
    let hits = result["results"][0]["passages"]
        .as_array()
        .expect("passages");
    assert_eq!(hits.len(), 2, "{hits:?}");
    assert_eq!(hits[0]["text"], "## 2024-01-01 Budget");
    assert_eq!(hits[1]["text"], "## 2024-02-01 Budget");
    Ok(())
}

/// Checks that each cited heading carries only its own text, date and range.
#[test]
fn raw_heading_hits_keep_distinct_sources() -> TestResult {
    let source = "## 2024-01-01\0 Budget $100\r\nOriginal.\r\n## 2024-03-01 Budget $250\r\n";
    let sandbox = wiki(&[("log.md", source)])?;
    let report = document(
        &sandbox,
        &["search", "--raw", "headings:budget", "--passages", "2"],
    )?;
    let passages = report["results"][0]["passages"]
        .as_array()
        .expect("passages");
    assert_eq!(passages.len(), 2);
    for (hit, line, date) in [
        (&passages[0], 1, "2024-01-01"),
        (&passages[1], 3, "2024-03-01"),
    ] {
        assert_eq!(hit["line_start"], line);
        assert_eq!(hit["line_end"], line);
        assert_eq!(hit["event_date"], date);
        let start = usize::try_from(hit["byte_start"].as_u64().expect("byte_start"))?;
        let end = usize::try_from(hit["byte_end"].as_u64().expect("byte_end"))?;
        assert_eq!(hit["text"], &source[start..end]);
    }
    Ok(())
}

/// A raw heading query retains source coordinates when earlier headings
/// have been filtered out of the full-text column.
#[test]
fn dated_heading_coordinates_are_relative_to_the_original_page() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("log.md"),
        "## [2024-04-01] Return\nLater.\n## [2024-03-10] Crossing\nEarlier.\n",
    )?;
    let output = sandbox.run(&[
        "search",
        "--raw",
        "headings:crossing",
        "--before",
        "2024-03-15",
        "--passages",
        "1",
        "--json",
    ])?;
    assert!(output.status.success(), "{output}");
    let document: Value = serde_json::from_str(&output.stdout)?;
    let hit = &document["results"][0]["passages"][0];
    assert_eq!(hit["line_start"], 3);
    assert_eq!(hit["event_date"], "2024-03-10");
    assert!(!output.stdout.contains("Return"));
    Ok(())
}

/// Checks that an empty heading cannot absorb a later match across an excluded section.
#[test]
fn the_best_dated_heading_keeps_its_source_and_score() -> TestResult {
    let sandbox = wiki(&[
        (
            "log.md",
            "---\nevent_date: 2024-01-01\n---\n#\n## 2024-04-01 Later\n## 2024-01-02 Q\n",
        ),
        ("other.md", "## 2024-01-02 Q and A about the next ferry\n"),
    ])?;
    let args = [
        "search",
        "--raw",
        "headings:Q",
        "--before",
        "2024-02-01",
        "--passages",
        "1",
        "--min-score",
        "1",
    ];
    let report = document(&sandbox, &args)?;
    assert_eq!(paths(&report), ["log.md"]);
    assert_eq!(report["summary"]["candidates"], 2);
    let passage = &report["results"][0]["passages"][0];
    assert_eq!(passage["line_start"], 6);
    assert_eq!(passage["text"], "## 2024-01-02 Q");
    Ok(())
}

/// Checks that an undated successor cannot retire a page at a known cutoff.
#[test]
fn historical_search_keeps_the_last_dated_revision() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("original.md"),
        "---\nevent_date: '2024-01-01'\nmemory_id: prev\n---\nBudget of 100k.\n",
    )?;
    fs::write(
        sandbox.work().join("revision.md"),
        "---\nsupersedes: prev\n---\nBudget of 125k.\n",
    )?;
    let output = sandbox.run(&[
        "search",
        "budget",
        "--current-only",
        "--as-of",
        "2024-02-01",
        "--json",
    ])?;
    assert!(output.status.success(), "{output}");
    let document: Value = serde_json::from_str(&output.stdout)?;
    let hits = document["results"].as_array().expect("results");
    assert_eq!(hits.len(), 1, "{output}");
    assert_eq!(hits[0]["path"], "original.md");
    Ok(())
}

/// Checks that expanding a hit respects dates within a page, including the next heading.
#[test_case(&["--neighbors", "2", "--before", "2024-03-12"]; "adjacent sections")]
#[test_case(&["--conversation", "--as-of", "2024-03-11"]; "conversation turns")]
fn extra_context_stays_within_the_date_range(options: &[&str]) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("trip.md"),
        "---\nevent_date: '2024-03-10'\n---\n\
         ## [2024-03-09] Cancelled\nuser: The bus is unavailable.\n\
         ## [2024-03-10] Booking\nuser: I reserved two seats.\n\
         ## [2024-03-11] Departure\nuser: When does the ferry leave?\nassistant: At noon.\n\
         ## [2024-03-12] Delay\nuser: We left at midnight.\n",
    )?;
    let mut command = sandbox.command(&["search", "ferry", "--after", "2024-03-10", "--json"]);
    command.args(options);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    let document: Value = serde_json::from_str(&output.stdout)?;
    let passages = &document["results"][0]["passages"];
    let text = passages
        .as_array()
        .expect("passages")
        .iter()
        .map(|passage| passage["text"].as_str().expect("text"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("ferry") && text.contains("noon"), "{text}");
    if options.contains(&"--neighbors") {
        assert!(text.contains("two seats"), "{text}");
    }
    for excluded in ["unavailable", "Delay", "midnight"] {
        assert!(!text.contains(excluded), "{text}");
    }
    Ok(())
}

/// Checks that separate conversations on one page share the passage limit.
#[test]
fn conversation_respects_the_passage_limit() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("chat.md"),
        "## March\nuser: ferry\n## April\nuser: ferry\n",
    )?;
    let output = sandbox.run(&[
        "search",
        "ferry",
        "--conversation",
        "--passages",
        "1",
        "--json",
    ])?;
    assert!(output.status.success(), "{output}");
    let document: Value = serde_json::from_str(&output.stdout)?;
    let passages = document["results"][0]["passages"]
        .as_array()
        .expect("passages");
    assert_eq!(passages.len(), 1, "{output}");
    assert_eq!(passages[0]["role"], "user");
    Ok(())
}

/// Checks that long early turns cannot exhaust an outline before the final stop.
#[test_case(600)]
#[test_case(1_100)]
#[test_case(1_200)]
fn a_short_outline_reaches_the_end_of_the_trip(budget: usize) -> TestResult {
    let details = "The crew took readings of the wind and tides. ".repeat(8);
    let crossing = format!("user: We kept sailing south. {details}\nassistant: Duly noted.\n");
    let log = format!(
        "user: Our voyage began in Lisbon.\nassistant: Safe travels.\n\
         {}user: We finally arrived in Dakar. {details}\nassistant: Welcome ashore.\n",
        crossing.repeat(8)
    );
    let sandbox = wiki(&[("log.md", &log)])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "Summarize our voyage",
            "--blend",
            "--focused",
            "--outline",
            "--turn-budget",
            &budget.to_string(),
        ],
    )?;
    let outline = result["results"][0]["passages"]
        .as_array()
        .expect("passages")
        .iter()
        .map(|p| p["text"].as_str().expect("text"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(outline.chars().count() <= budget, "{outline}");
    let (_, later) = outline.split_once("Lisbon").expect("departure");
    assert!(
        later.contains("user: We finally arrived in Dakar."),
        "{outline}"
    );
    Ok(())
}

/// Checks that conversations and unlabelled prose share the same character budget.
#[test]
fn context_budget_counts_passages_across_pages() -> TestResult {
    const BUDGET: usize = 400;
    let sandbox = Sandbox::wiki()?;
    let details = "雪".repeat(BUDGET);
    fs::write(
        sandbox.work().join("chat.md"),
        format!("user: What is the forecast?\nassistant: {details}\n"),
    )?;
    fs::write(
        sandbox.work().join("notes.md"),
        format!("Forecast: {details}\n"),
    )?;
    let output = sandbox.run(&[
        "search",
        "forecast",
        "--conversation",
        "--context-budget",
        &BUDGET.to_string(),
        "--json",
    ])?;
    assert!(output.status.success(), "{output}");
    let document: Value = serde_json::from_str(&output.stdout)?;
    let hits = document["results"].as_array().expect("results");
    assert_eq!(hits.len(), 2, "{output}");
    for hit in hits {
        let text = hit["passages"][0]["text"].as_str().expect("text");
        assert!(text.to_lowercase().contains("forecast"), "{hit}");
    }
    let characters: usize = hits
        .iter()
        .flat_map(|hit| hit["passages"].as_array().expect("passages"))
        .map(|passage| passage["text"].as_str().expect("text").chars().count())
        .sum();
    assert!(characters <= BUDGET, "{output}");
    Ok(())
}

/// Checks that the byte limit includes JSON escaping and the final newline.
#[test]
fn clipping_an_oversized_passage_preserves_utf8_and_valid_json() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join("labels.md"),
        format!("Label: {}\n", "\"雪\" ".repeat(300)),
    )?;
    let args = ["search", "label", "--unit", "passage", "--json"];
    let full = sandbox.run(&args)?;
    assert!(full.status.success(), "{full}");
    let limit = |bytes: usize| {
        let mut command = sandbox.command(&args);
        command.args(["--max-bytes", &bytes.to_string()]);
        sandbox.observe(command)
    };
    let exact = limit(full.stdout.len())?;
    assert!(exact.status.success(), "{exact}");
    assert_eq!(exact.stdout, full.stdout);
    // Switching the truncation flag from false to true already saves one byte.
    let budget = full.stdout.len() - "雪".len();
    let clipped = limit(budget)?;
    assert!(clipped.status.success(), "{clipped}");
    assert!(clipped.stdout.len() <= budget, "{clipped}");
    assert!(clipped.stdout.ends_with('\n'));
    let document: Value = serde_json::from_str(&clipped.stdout)?;
    assert_eq!(document["summary"]["truncated"], true);
    let text = document["results"][0]["passages"][0]["text"]
        .as_str()
        .expect("text");
    assert!(text.starts_with("Label: \"雪\""), "{text}");
    assert!(!text.contains(char::REPLACEMENT_CHARACTER), "{text}");
    Ok(())
}

/// Checks that a budget smaller than the empty JSON document emits an error without data.
#[test_case("walrus"; "hit")]
#[test_case("seal"; "miss")]
fn an_impossible_json_budget_leaves_stdout_empty(query: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("ice.md"), "walrus\n")?;
    let output = sandbox.run(&["search", query, "--max-bytes", "1", "--json"])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert!(output.stderr.contains("--max-bytes"), "{output}");
    Ok(())
}

/// Checks that marker text in the indexed title cannot displace a description match.
#[test_case("trip.md", r#""\uE000«ghost»\uE001""#; "decoded YAML")]
#[test_case("\u{E000}«ghost»\u{E001}.md", "Trip"; "filename")]
fn literal_markers_do_not_count_as_title_matches(path: &str, title: &str) -> TestResult {
    let source = format!("---\ntitle: {title}\ndesc: ferry\n---\n");
    let sandbox = wiki(&[(path, &source)])?;
    let result = document(&sandbox, &["search", "ferry", "--show-meta"])?;
    let hit = &result["results"][0]["passages"][0];
    assert_eq!(hit["match_field"], "desc");
    assert_eq!(hit["line_start"], 3);
    assert_eq!(hit["text"], "ferry");
    Ok(())
}

/// Checks that metadata coordinates locate the source even when the index
/// joins several values or folds a multiline field.
#[test]
fn metadata_spans_refer_to_source_lines() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let source = "---\r\nname: Café\r\ntitle: Cafés Glacier\r\ndesc: |\r\n  Winter\r\n  forecast\r\n---\r\n# Notes\r\n## Ferry";
    fs::write(sandbox.work().join("harbor.md"), source)?;
    for (query, first, last, excerpt) in [
        ("title:cafe", 2, 2, "name: Café"),
        ("title:glacier", 3, 3, "title: Cafés Glacier"),
        ("desc:forecast", 4, 6, "desc: |\r\n  Winter\r\n  forecast"),
        ("headings:ferry", 9, 9, "## Ferry"),
        ("title:harbor", 1, 1, ""),
    ] {
        let output = sandbox.run(&["search", query, "--raw", "--passages", "1", "--json"])?;
        assert!(output.status.success(), "{output}");
        let document: Value = serde_json::from_str(&output.stdout)?;
        let hit = &document["results"][0]["passages"][0];
        assert_eq!(hit["line_start"], first, "{query}");
        assert_eq!(hit["line_end"], last, "{query}");
        let start = usize::try_from(hit["byte_start"].as_u64().expect("byte_start"))?;
        let end = usize::try_from(hit["byte_end"].as_u64().expect("byte_end"))?;
        assert_eq!(&source[start..end], excerpt, "{query}");
    }
    Ok(())
}

/// Checks that relaxed title matches distinguish a filename from dated frontmatter.
#[test]
fn title_hits_report_only_the_metadata_the_page_supplies() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("ferry.md"), "No sailing on Sundays.\n")?;
    fs::write(
        sandbox.work().join("schedule.md"),
        "---\ntitle: Ferry schedule\nevent_date: '1970-01-01'\n\
         created: '1970-01-01T01:00:01+01:00'\nupdated: '1970-01-01T00:00:02.125Z'\n\
         ---\nSee the departures board.\n",
    )?;
    let search = |options: &[&str]| {
        let mut command = sandbox.command(&[
            "search",
            "timetable for fer",
            "--prefix",
            "--relaxed",
            "--limit",
            "2",
        ]);
        command.args(options);
        sandbox.observe(command)
    };
    let text = search(&["--with-heading", "--show-meta"])?;
    assert!(text.status.success(), "{text}");
    assert!(text.stdout.contains("L2-2 (title) [1970-01-01]"), "{text}");
    let output = search(&["--with-heading", "--show-meta", "--json"])?;
    assert!(output.status.success(), "{output}");
    let document: Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(document["summary"]["mode"], "any");
    let hits = document["results"].as_array().expect("results");
    let hit = |path: &str| hits.iter().find(|hit| hit["path"] == path).expect("page");
    assert_eq!(hit("ferry.md")["meta"], json!({"title": "ferry"}));
    assert_eq!(
        hit("schedule.md")["meta"],
        json!({
            "title": "Ferry schedule",
            "event_date": "1970-01-01",
            "event_at": 0,
            "created_at": 1_000_000,
            "updated_at": 2_125_000
        })
    );
    for hit in hits {
        let passage = &hit["passages"][0];
        assert_eq!(passage["match_field"], "title");
        assert!(passage.get("heading").is_none());
        assert!(passage.get("heading_line").is_none());
    }

    // Neither page mentions a timetable. The score floor applies to both
    // snippets and evidence even when the query falls back to any term.
    for options in [
        &["--min-score", "1"][..],
        &["--min-score", "1", "--show-meta"],
    ] {
        let strict = search(options)?;
        assert_eq!(strict.status.code(), Some(1), "{strict}");
        assert_eq!(strict.stdout, "");
    }
    Ok(())
}

/// Checks that a byte budget selects the strongest hits before sorting them by date.
#[test]
fn chronological_text_keeps_the_most_relevant_pages() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    for (path, date, title, heading) in [
        ("early.md", "2024-01-03", "Notes", "Departure"),
        ("middle.md", "2024-01-05", "Wildlife", "Walrus"),
        ("late.md", "2024-01-07", "Walrus", "Walrus sightings"),
    ] {
        fs::write(
            sandbox.work().join(path),
            format!(
                "---\ntitle: {title}\nevent_date: '{date}'\n---\n## {heading}\n\
                 We saw a walrus yesterday.\n"
            ),
        )?;
    }
    let search = |options: &[&str]| {
        let mut command = sandbox.command(&[
            "search",
            "walrus",
            "--with-heading",
            "--show-meta",
            "--resolve-dates",
        ]);
        command.args(options);
        sandbox.observe(command)
    };
    let ranked = search(&["--limit", "2"])?;
    assert!(ranked.status.success(), "{ranked}");
    let budget = ranked.stdout.len();
    let clipped = search(&[
        "--order",
        "chronological",
        "--max-bytes",
        &budget.to_string(),
    ])?;
    assert!(clipped.status.success(), "{clipped}");
    assert_eq!(clipped.stdout.len(), budget);
    assert_eq!(
        clipped.stderr,
        format!("Output truncated at {budget} bytes.\n")
    );
    assert!(!clipped.stdout.contains("early.md"), "{clipped}");
    let (first, last) = clipped.stdout.split_once("late.md").expect("latest page");
    assert!(
        first.contains("middle.md  [2024-01-05]  Wildlife"),
        "{clipped}"
    );
    assert!(first.contains("5: ## Walrus"), "{clipped}");
    assert!(first.contains("yesterday = 2024-01-04"), "{clipped}");
    assert!(last.contains("yesterday = 2024-01-06"), "{clipped}");
    Ok(())
}
