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

/// Checks the original source bytes and inclusive line numbers of a citation.
fn assert_source(page: &str, hit: &Value, first: usize, last: usize, source: &str) {
    let start = page.find(source).expect("source in page");
    assert_eq!(hit["line_start"], first, "{hit}");
    assert_eq!(hit["line_end"], last, "{hit}");
    assert_eq!(hit["byte_start"], start, "{hit}");
    assert_eq!(hit["byte_end"], start + source.len(), "{hit}");
}

/// Checks that a search with no earlier hits never retries with the cutoff day included.
#[test]
fn before_excludes_the_named_day_even_if_it_is_the_only_hit() -> TestResult {
    let page = "---\nevent_date: '2024-03-15'\n---\nA walrus surfaced.\n";
    let sandbox = wiki(&[("ice.md", page)])?;
    let search =
        |query: &str| sandbox.run(&["search", query, "--any", "--temporal-intent", "--json"]);
    let later = search("walrus before 2024-03-16")?;
    assert!(later.status.success(), "{later}");
    let same_day = search("walrus before 2024-03-15")?;
    assert_eq!(same_day.status.code(), Some(1), "{same_day}");
    assert_eq!(same_day.stderr, "No matches found.\n");
    let report: Value = serde_json::from_str(&same_day.stdout)?;
    assert_eq!(report["results"], json!([]));
    Ok(())
}

/// Checks that only eligible matches count toward the passage limit or appear in snippets.
#[test_case(&[], &["boat ferry"]; "only one term in the earlier snippet")]
#[test_case(&["--passages", "1"], &["ferry", "--tag", "trip"]; "page tag only")]
#[test_case(&["--section"], &["iceberg"]; "later subheading")]
fn an_eligible_page_can_still_have_ineligible_sections(
    options: &[&str],
    excluded: &[&str],
) -> TestResult {
    let sandbox = wiki(&[(
        "log.md",
        "---\nevent_date: '2024-03-05'\ntags: [trip]\n---\n\
         ## [2024-03-10] Crossing\nThe boat docked.\n\
         ### [2024-04-01] Iceberg\nThe boat turned back. The ferry and boat are delayed.\n",
    )])?;
    let args = ["search", "--before", "2024-03-15", "--json"];
    let search = |query: &[&str]| sandbox.run(&[&args[..], query, options].concat());
    let late = search(excluded)?;
    assert_eq!(late.status.code(), Some(1), "{late}");
    let report: Value = serde_json::from_str(&late.stdout)?;
    assert_eq!(report["results"], json!([]));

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

/// Checks that a stale leader counts as a candidate but cannot take a
/// result slot or set the score floor for the remaining pages.
#[test]
fn stale_hits_do_not_displace_readable_pages() -> TestResult {
    let sandbox = wiki(&[
        ("first.md", "---\ntitle: Apricot\n---\napricot\n"),
        ("second.md", "apricot\n"),
        ("third.md", "apricot\n"),
        ("fourth.md", "The orchard has one apricot tree.\n"),
    ])?;
    let args = ["search", "apricot", "--passages", "1"];
    let best = [&args[..], &["--min-score", "1"]].concat();
    assert_eq!(paths(&document(&sandbox, &best)?), ["first.md"]);
    fs::write(sandbox.work().join("first.md"), [0xff])?;

    let search = |options: &[&str], code| -> TestResult<Value> {
        let output = sandbox.run(&[&args[..], options, &["--json"]].concat())?;
        assert_eq!(output.status.code(), Some(code), "{output}");
        Ok(serde_json::from_str(&output.stdout)?)
    };
    let limited = search(&["--limit", "1"], 0)?;
    assert_eq!(paths(&limited), ["second.md"]);
    assert_eq!(limited["summary"]["candidates"], 2);
    let capped = search(&["--limit", "1", "--candidates", "1"], 1)?;
    assert_eq!(capped["results"], json!([]));
    assert_eq!(capped["summary"]["candidates"], 1);
    let tied = search(&["--min-score", "1"], 0)?;
    assert_eq!(paths(&tied), ["second.md", "third.md"]);
    assert_eq!(tied["summary"]["candidates"], 4);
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
    assert_eq!(paths(&filtered), ["both.md"]);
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
    let output = sandbox.run(&[&args[..], &["--candidates", "10"]].concat())?;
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

/// Checks that a relaxed retry keeps the filters and reports its own candidate count.
#[test]
fn relaxed_evidence_counts_only_the_fallback_candidates() -> TestResult {
    let sandbox = wiki(&[
        (
            "old.md",
            "---\ntags: [trip]\n---\n## 2024-01-01\nferry harbor\n",
        ),
        ("new.md", "---\ntags: [trip]\n---\n## 2024-03-01\nferry\n"),
        ("other.md", "## 2024-03-01\nferry harbor\n"),
    ])?;
    let report = document(
        &sandbox,
        &[
            "search",
            "ferry harbor",
            "--relaxed",
            "--passages",
            "1",
            "--tag",
            "trip",
            "--after",
            "2024-02-01",
        ],
    )?;
    assert_eq!(paths(&report), ["new.md"]);
    assert_eq!(report["summary"]["mode"], "any");
    // The strict pass considers only old.md. The retry considers both tagged pages.
    assert_eq!(report["summary"]["candidates"], 2);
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
    assert_eq!(document(&sandbox, &args)?, plain);
    let evidence = document(&sandbox, &[&args[..], &["--show-meta"]].concat())?;
    assert_eq!(paths(&evidence), ["log.md"]);
    let hit = &evidence["results"][0];
    assert_eq!(hit["score"], plain["results"][0]["score"]);
    assert_eq!(hit["normalized_score"], 1.0);
    Ok(())
}

/// Checks that a matching folder or tag cannot supply missing query terms.
#[test_case(&["ferry harbor"]; "folder name")]
#[test_case(&["& —", "--tag", "trip"]; "tag without query tokens")]
#[test_case(&["ferry \u{e000}", "--tag", "trip"]; "tag with a missing private use character")]
fn filters_do_not_raise_the_relevance_score(query: &[&str]) -> TestResult {
    let sandbox = wiki(&[("harbor/log.md", "---\ntags: [trip]\n---\nFerry service.\n")])?;
    let args = [&["search", "--any", "--min-score", "1"][..], query].concat();
    for options in [&[][..], &["--show-meta"]] {
        let output = sandbox.run(&[&args[..], options].concat())?;
        assert_eq!(output.status.code(), Some(1), "{output}");
        assert_eq!(output.stdout, "");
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
    let sandbox = wiki(&[("log.md", &source)])?;
    let args = [&["search", query, "--max-bytes", "1000"][..], options].concat();
    let result = document(&sandbox, &args)?;
    let hit = &result["results"][0]["passages"][0];
    assert_eq!(hit["event_date"], "2024-03-10");
    assert_eq!(hit["text"], section.replace("\r\n", "\n"));
    assert_source(&source, hit, 3, 4, section);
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

    let live = document(&sandbox, &["search", "ferry", "--unit", "passage"])?;
    let hits = &live["results"][0]["passages"];
    assert_eq!(hits.as_array().expect("passages").len(), 1);
    assert_eq!(hits[0]["match_field"], "heading");
    assert_eq!(hits[0]["event_date"], "2024-03-10");
    assert_eq!(hits[0]["text"], heading);
    assert_source(&source, &hits[0], 2, 2, heading);

    let chat = document(
        &sandbox,
        &["search", "ferry", "--conversation", "--passages", "1"],
    )?;
    assert_eq!(&chat["results"][0]["passages"], hits);
    let saved = sandbox.run(&["update", "--snapshot"])?;
    assert!(saved.status.success(), "{saved}");
    let id = saved.stdout.strip_suffix('\n').expect("snapshot ID");
    fs::remove_file(sandbox.work().join("log.md"))?;
    let snapshot = document(
        &sandbox,
        &[
            "search",
            "heading:ferry",
            "--raw",
            "--snapshot",
            id,
            "--neighbors",
            "1",
        ],
    )?;
    assert_eq!(&snapshot["results"][0]["passages"], hits);
    Ok(())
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

/// Checks that filtering out an earlier heading leaves each citation
/// pointing at the same line and bytes in the original page.
#[test]
fn raw_heading_hits_keep_distinct_sources() -> TestResult {
    let late = "## 2024-03-01\0 Budget $250";
    let early = "## 2024-01-01 Budget $100";
    let source = format!("{late}\r\nRevised.\r\n{early}\r\n");
    let sandbox = wiki(&[("log.md", &source)])?;
    let args = ["search", "--raw", "headings:budget", "--passages", "2"];
    let report = document(&sandbox, &args)?;
    let hits = report["results"][0]["passages"]
        .as_array()
        .expect("passages");
    assert_eq!(hits.len(), 2);
    for (hit, line, date, text) in [
        (&hits[0], 1, "2024-03-01", late),
        (&hits[1], 3, "2024-01-01", early),
    ] {
        assert_eq!(hit["event_date"], date);
        assert_eq!(hit["text"], text);
        assert_source(&source, hit, line, line, text);
    }
    let earlier = document(&sandbox, &[&args[..], &["--before", "2024-02-01"]].concat())?;
    assert_eq!(earlier["results"][0]["passages"], json!([hits[1]]));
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

/// Checks that every page gets its first excerpt before any page gets a second.
#[test]
fn byte_budget_preserves_page_diversity() -> TestResult {
    let log = "## Morning\nFerry delayed.\n## Evening\nFerry resumed.\n";
    let sandbox = wiki(&[("a.md", log), ("b.md", log)])?;
    let args = ["search", "ferry", "--json"];
    let one = sandbox.run(&[&args[..], &["--passages", "1"]].concat())?;
    let both = sandbox.run(&[&args[..], &["--passages", "2"]].concat())?;
    assert!(one.status.success(), "{one}");
    assert!(both.status.success(), "{both}");

    // The pages are identical, so half the extra bytes buy one more passage.
    let extra = (both.stdout.len() - one.stdout.len()) / 2;
    for (budget, counts) in [
        (one.stdout.len(), [1, 1]),
        (one.stdout.len() + extra, [2, 1]),
    ] {
        let options = ["--passages", "2", "--max-bytes", &budget.to_string()];
        let output = sandbox.run(&[&args[..], &options].concat())?;
        assert!(output.status.success(), "{output}");
        assert!(output.stdout.len() <= budget, "{output}");
        let report: Value = serde_json::from_str(&output.stdout)?;
        assert_eq!(report["summary"]["truncated"], true);
        assert_eq!(paths(&report), ["a.md", "b.md"]);
        let hits = report["results"].as_array().expect("results");
        for (hit, count) in hits.iter().zip(counts) {
            assert_eq!(hit["passages"].as_array().expect("passages").len(), count);
        }
    }
    Ok(())
}

/// Checks that an excerpt clipped twice still cites its entire source line.
/// The byte limit includes JSON escaping and the last newline.
#[test]
fn clipping_a_wide_line_preserves_the_match_and_source_span() -> TestResult {
    let padding = "\"雪\" ".repeat(300);
    let line = format!("{padding}Label: {padding}");
    let source = format!("{line}\r\n## Unrelated\r\nMore notes");
    let sandbox = wiki(&[("labels.md", &source)])?;
    let args = ["search", "label", "--passages", "1", "--json"];
    let full = sandbox.run(&args)?;
    assert!(full.status.success(), "{full}");
    let limit =
        |bytes: usize| sandbox.run(&[&args[..], &["--max-bytes", &bytes.to_string()]].concat());
    let exact = limit(full.stdout.len())?;
    assert!(exact.status.success(), "{exact}");
    assert_eq!(exact.stdout, full.stdout);

    let budget = full.stdout.len() - "雪".len();
    let clipped = limit(budget)?;
    assert!(clipped.status.success(), "{clipped}");
    assert!(clipped.stdout.len() <= budget, "{clipped}");
    assert!(clipped.stdout.ends_with('\n'));
    let report: Value = serde_json::from_str(&clipped.stdout)?;
    assert_eq!(report["summary"]["truncated"], true);
    let hit = &report["results"][0]["passages"][0];
    let text = hit["text"].as_str().expect("text");
    assert!(text.contains("\"雪\" Label: \"雪\""), "{text}");
    assert!(text.starts_with("...") && text.ends_with("..."), "{text}");
    assert!(!text.contains(char::REPLACEMENT_CHARACTER), "{text}");
    assert_source(&source, hit, 1, 1, &line);
    Ok(())
}

/// Checks that a hit stays a success even if only the empty report fits.
#[test_case("walrus", 0, true; "truncated hit")]
#[test_case("seal", 1, false; "miss")]
fn an_empty_report_is_distinct_from_an_impossible_byte_limit(
    query: &str,
    status: i32,
    truncated: bool,
) -> TestResult {
    let sandbox = wiki(&[("ice.md", "walrus\n")])?;
    let search = |budget: &str| sandbox.run(&["search", query, "--max-bytes", budget, "--json"]);
    let empty = search("256")?;
    assert_eq!(empty.status.code(), Some(status), "{empty}");
    let report: Value = serde_json::from_str(&empty.stdout)?;
    assert_eq!(report["results"], json!([]));
    assert_eq!(report["summary"]["truncated"], truncated);
    let output = search("1")?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert!(output.stderr.contains("--max-bytes"), "{output}");
    Ok(())
}

/// Checks that marker text in the indexed title cannot displace a description match.
#[test_case("trip.md", r#""\u00021:ghost\u00031:""#; "decoded YAML")]
#[test_case("\x02ghost\x03.md", "Trip"; "filename")]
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
    let desc = "desc: |\r\n  Winter\r\n  forecast";
    let source = format!(
        "---\r\nname: Café\r\ntitle: Cafés Glacier\r\n{desc}\r\n---\r\n# Notes\r\n## Ferry"
    );
    let sandbox = wiki(&[("harbor.md", &source)])?;
    for (field, term, first, last, excerpt) in [
        ("title", "cafe", 2, 2, "name: Café"),
        ("title", "glacier", 3, 3, "title: Cafés Glacier"),
        ("desc", "forecast", 4, 6, desc),
        ("headings", "ferry", 9, 9, "## Ferry"),
        ("title", "harbor", 1, 1, ""),
    ] {
        let query = format!("{field}:{term}");
        let report = document(&sandbox, &["search", &query, "--raw", "--passages", "1"])?;
        let hit = &report["results"][0]["passages"][0];
        assert_eq!(hit["match_field"], field, "{query}");
        assert_source(&source, hit, first, last, excerpt);
    }
    Ok(())
}

/// Checks that relaxed title matches distinguish a filename from dated frontmatter.
#[test]
fn title_hits_report_only_the_metadata_the_page_supplies() -> TestResult {
    let sandbox = wiki(&[
        ("ferry.md", "No sailing on Sundays.\n"),
        (
            "schedule.md",
            "---\ntitle: Ferry schedule\nevent_date: '1970-01-01'\n\
             created: '1970-01-01T01:00:01+01:00'\nupdated: '1970-01-01T00:00:02.125Z'\n\
             ---\nSee the departures board.\n",
        ),
    ])?;
    let args = ["search", "timetable for fer", "--prefix", "--relaxed"];
    let rich = [&args[..], &["--with-heading", "--show-meta"]].concat();
    let text = sandbox.run(&rich)?;
    assert!(text.status.success(), "{text}");
    assert!(text.stdout.contains("L2-2 (title) [1970-01-01]"), "{text}");
    let report = document(&sandbox, &rich)?;
    assert_eq!(report["summary"]["mode"], "any");
    let hits = report["results"].as_array().expect("results");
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
        let strict = sandbox.run(&[&args[..], options].concat())?;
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
    let args = [
        "search",
        "walrus",
        "--with-heading",
        "--show-meta",
        "--resolve-dates",
    ];
    let search = |options: &[&str]| sandbox.run(&[&args[..], options].concat());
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

/// Checks that `--compact-json` requires `--json`, preserves the exact JSON
/// schema on both plain page and evidence searches, respects `--max-bytes`
/// exact fit, truncation and impossible limits, and preserves UTF-8/quotes.
#[test]
fn compact_json_preserves_schema_truncation_and_plain_page_search() -> TestResult {
    let sandbox = wiki(&[
        ("alpha.md", "Ferry schedule \"雪\" departed.\n"),
        ("beta.md", "Ferry tickets confirmed.\n"),
    ])?;

    // Requires --json.
    let bad = sandbox.run(&["search", "ferry", "--compact-json"])?;
    assert_eq!(bad.status.code(), Some(2), "{bad}");
    assert!(bad.stderr.contains("--json"), "{bad}");

    // Plain page search (without evidence flags) stays plain schema.
    let plain_pretty = sandbox.run(&["search", "ferry", "--json"])?;
    let plain_compact = sandbox.run(&["search", "ferry", "--json", "--compact-json"])?;
    assert!(plain_pretty.status.success(), "{plain_pretty}");
    assert!(plain_compact.status.success(), "{plain_compact}");
    assert_eq!(plain_compact.stdout.lines().count(), 1);
    assert!(plain_compact.stdout.ends_with('\n'));
    assert!(plain_compact.stdout.len() < plain_pretty.stdout.len());
    let plain_pretty_val: Value = serde_json::from_str(&plain_pretty.stdout)?;
    let plain_compact_val: Value = serde_json::from_str(&plain_compact.stdout)?;
    assert_eq!(plain_compact_val, plain_pretty_val);
    assert!(plain_compact_val["results"][0].get("snippet").is_some());
    assert!(plain_compact_val["results"][0].get("passages").is_none());

    // Evidence search: exact schema equality, single line, smaller payload.
    let ev_pretty = sandbox.run(&["search", "ferry", "--passages", "1", "--json"])?;
    let ev_compact = sandbox.run(&[
        "search",
        "ferry",
        "--passages",
        "1",
        "--json",
        "--compact-json",
    ])?;
    assert!(ev_pretty.status.success(), "{ev_pretty}");
    assert!(ev_compact.status.success(), "{ev_compact}");
    assert_eq!(ev_compact.stdout.lines().count(), 1);
    assert!(ev_compact.stdout.ends_with('\n'));
    assert!(ev_compact.stdout.len() < ev_pretty.stdout.len());
    assert_eq!(
        serde_json::from_str::<Value>(&ev_compact.stdout)?,
        serde_json::from_str::<Value>(&ev_pretty.stdout)?
    );
    assert!(
        ev_compact.stdout.contains(r#"\"雪\""#),
        "{}",
        ev_compact.stdout
    );

    // Compact --max-bytes exact fit (including without --passages) and actual truncation.
    let full_len = ev_compact.stdout.len();
    let exact = sandbox.run(&[
        "search",
        "ferry",
        "--passages",
        "1",
        "--json",
        "--compact-json",
        "--max-bytes",
        &full_len.to_string(),
    ])?;
    assert!(exact.status.success(), "{exact}");
    assert_eq!(exact.stdout, ev_compact.stdout);
    let exact_val: Value = serde_json::from_str(&exact.stdout)?;
    assert_eq!(exact_val["summary"]["truncated"], false);

    let max_bytes_only = sandbox.run(&[
        "search",
        "ferry",
        "--json",
        "--compact-json",
        "--max-bytes",
        &full_len.to_string(),
    ])?;
    assert!(max_bytes_only.status.success(), "{max_bytes_only}");
    assert_eq!(max_bytes_only.stdout.lines().count(), 1);
    let max_bytes_val: Value = serde_json::from_str(&max_bytes_only.stdout)?;
    assert!(max_bytes_val["results"][0].get("passages").is_some());

    let one_hit = sandbox.run(&[
        "search",
        "ferry",
        "--passages",
        "1",
        "--limit",
        "1",
        "--json",
        "--compact-json",
    ])?;
    let trunc_budget = one_hit.stdout.len() + 2;
    assert!(trunc_budget < full_len);
    let truncated = sandbox.run(&[
        "search",
        "ferry",
        "--passages",
        "1",
        "--json",
        "--compact-json",
        "--max-bytes",
        &trunc_budget.to_string(),
    ])?;
    assert!(truncated.status.success(), "{truncated}");
    assert!(truncated.stdout.len() <= trunc_budget);
    assert_eq!(truncated.stdout.lines().count(), 1);
    let trunc_val: Value = serde_json::from_str(&truncated.stdout)?;
    assert_eq!(trunc_val["summary"]["truncated"], true);
    assert_eq!(trunc_val["results"].as_array().expect("results").len(), 1);

    // Empty result (miss) and impossible byte limit.
    let miss = sandbox.run(&[
        "search",
        "nonexistent",
        "--passages",
        "1",
        "--json",
        "--compact-json",
    ])?;
    assert_eq!(miss.status.code(), Some(1), "{miss}");
    assert_eq!(miss.stdout.lines().count(), 1);
    let miss_val: Value = serde_json::from_str(&miss.stdout)?;
    assert_eq!(miss_val["results"], json!([]));
    assert_eq!(miss_val["summary"]["truncated"], false);

    let tiny = sandbox.run(&[
        "search",
        "ferry",
        "--passages",
        "1",
        "--json",
        "--compact-json",
        "--max-bytes",
        "1",
    ])?;
    assert_eq!(tiny.status.code(), Some(2), "{tiny}");
    assert_eq!(tiny.stdout, "");
    Ok(())
}

/// Checks that `WIKI_SEARCH_TRACE` writes structured retrieval diagnostics
/// (budget expansion reason, per-page selection counts, sub-phase timings)
/// without changing stdout by a single byte.
#[test]
fn search_trace_sidecar_records_budget_selection_and_preserves_stdout() -> TestResult {
    let pad = "Routine harbor logistics notes recorded during shift handover. ".repeat(3);
    let body = format!(
        "user: Completed the final ferry review on May 3. {pad}\n\
         assistant: Recorded completion.\n\
         user: {pad}Completed final ferry review check two.\n\
         assistant: Logged two.\n\
         user: {pad}Completed final ferry review check three.\n\
         assistant: Logged three.\n\
         user: Copper booked March 1.\n\
         assistant: Noted copper.\n"
    );
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("chat.md"), &body)?;

    let args = [
        "search",
        "copper completed final ferry review",
        "--focused",
        "--any",
        "--turn-budget",
        "320",
        "--context-budget",
        "900",
        "--expand-budget",
        "--json",
        "--compact-json",
    ];
    let baseline = sandbox.run(&args)?;
    assert!(baseline.status.success(), "{baseline}");

    let trace_path = sandbox.work().join(".wiki/search_trace.jsonl");
    let mut cmd = sandbox.command(&args);
    cmd.env("WIKI_SEARCH_TRACE", &trace_path);
    let traced = sandbox.observe(cmd)?;
    assert!(traced.status.success(), "{traced}");
    assert_eq!(traced.stdout, baseline.stdout);

    let line = fs::read_to_string(&trace_path)?;
    assert_eq!(line.lines().count(), 1);
    let rec: Value = serde_json::from_str(line.trim())?;
    assert_eq!(rec["schema_version"], 1);
    assert_eq!(rec["status"], "ok");
    assert_eq!(rec["budget_active"], true);
    assert_eq!(rec["budget_expansion_reason"], "expand_budget");
    assert_eq!(rec["turn_budget_base"], 320);
    assert_eq!(rec["turn_budget_effective"], 900);
    assert_eq!(rec["selected_pages"], 1);
    assert_eq!(rec["rendered_pages"], 1);
    assert_eq!(rec["rendered_truncated"], false);
    assert_eq!(rec["observed_rank_depth"], 1);
    assert_eq!(rec["ranked_pages_truncated"], false);
    let page = &rec["top_ranked_pages"][0];
    assert_eq!(page["path"], "chat.md");
    assert_eq!(page["selected"], true);
    assert_eq!(page["budget_active"], true);
    assert!(
        page["primary_turns"].as_u64().expect("primary") >= 1,
        "{rec}"
    );
    assert!(
        page["coverage_reserved_turns"].as_u64().expect("cov") >= 1,
        "{rec}"
    );
    assert!(rec["timings_ms"]["total_ms"].as_f64().expect("ms") >= 0.0);
    Ok(())
}

/// Verifies pre-limit ranked page capture (`ranked_pages > limit`), `WIKI_SEARCH_TRACE_ID`,
/// post-render `--max-bytes` truncation telemetry, `--passages 1` final survival stats,
/// non-conversation `budget_active: false`, symlink refusal, and `0600` permissions.
#[test]
fn search_trace_sidecar_pre_limit_depth_truncation_and_safety() -> TestResult {
    use std::os::unix::fs::MetadataExt as _;
    use std::os::unix::fs::symlink;

    let sandbox = Sandbox::wiki()?;
    for i in 1..=5 {
        let content = format!(
            "user: Cobalt dispatch note {i} with distinct marker alpha{i}.\n\
             assistant: Logged cobalt entry {i}.\n\n\
             user: Routine filler turn unrelated to anything.\n\
             assistant: Acknowledged filler.\n\n\
             user: Second cobalt check {i} for beta{i}.\n\
             assistant: Confirmed second cobalt check {i}.\n"
        );
        fs::write(sandbox.work().join(format!("p{i}.md")), content)?;
    }

    // 1. Pre-limit overflow capture + --max-bytes render truncation + search_id + 0600 mode
    let trace_path = sandbox.work().join(".wiki/deep_trace.jsonl");
    let mut cmd = sandbox.command(&[
        "search",
        "cobalt",
        "--focused",
        "--limit",
        "2",
        "--max-bytes",
        "420",
        "--json",
        "--compact-json",
    ]);
    cmd.env("WIKI_SEARCH_TRACE", &trace_path);
    cmd.env("WIKI_SEARCH_TRACE_ID", "req-deep-42");
    let out = sandbox.observe(cmd)?;
    assert!(out.status.success(), "{out}");
    assert_eq!(fs::metadata(&trace_path)?.mode() & 0o777, 0o600);

    let rec: Value = serde_json::from_str(fs::read_to_string(&trace_path)?.trim())?;
    assert_eq!(rec["search_id"], "req-deep-42");
    assert_eq!(rec["status"], "ok");
    assert_eq!(rec["ranked_pages"], 5);
    assert_eq!(rec["observed_rank_depth"], 5);
    assert_eq!(rec["ranked_pages_truncated"], false);
    assert_eq!(rec["selected_pages"], 2);
    assert_eq!(rec["rendered_truncated"], true);
    assert!(rec["rendered_pages"].as_u64().expect("rendered") < 2);
    let pages = rec["top_ranked_pages"].as_array().expect("pages");
    assert_eq!(pages.len(), 5);
    assert_eq!(pages[0]["selected"], true);
    assert_eq!(pages[1]["selected"], true);
    assert_eq!(pages[2]["selected"], false);
    assert_eq!(pages[2]["rank"], 3);
    assert_eq!(pages[4]["rank"], 5);

    // 2. --passages 1 drops second non-adjacent matched group -> dropped_matched_turns >= 1
    let p_trace = sandbox.work().join(".wiki/passages_trace.jsonl");
    let mut cmd2 = sandbox.command(&[
        "search",
        "cobalt",
        "--focused",
        "--limit",
        "1",
        "--passages",
        "1",
        "--json",
        "--compact-json",
    ]);
    cmd2.env("WIKI_SEARCH_TRACE", &p_trace);
    let out2 = sandbox.observe(cmd2)?;
    assert!(out2.status.success(), "{out2}");
    let rec2: Value = serde_json::from_str(fs::read_to_string(&p_trace)?.trim())?;
    assert!(
        rec2["top_ranked_pages"][0]["dropped_matched_turns"]
            .as_u64()
            .expect("dropped")
            >= 1,
        "{rec2}"
    );

    // 3. Non-conversation --unit passage -> budget_active: false, budget_chars: 0
    let nc_trace = sandbox.work().join(".wiki/nonconv_trace.jsonl");
    let mut cmd3 = sandbox.command(&[
        "search",
        "cobalt",
        "--unit",
        "passage",
        "--limit",
        "1",
        "--json",
        "--compact-json",
    ]);
    cmd3.env("WIKI_SEARCH_TRACE", &nc_trace);
    let out3 = sandbox.observe(cmd3)?;
    assert!(out3.status.success(), "{out3}");
    let rec3: Value = serde_json::from_str(fs::read_to_string(&nc_trace)?.trim())?;
    assert_eq!(rec3["budget_active"], false);
    assert_eq!(rec3["top_ranked_pages"][0]["budget_active"], false);
    assert_eq!(rec3["top_ranked_pages"][0]["budget_chars"], 0);

    // 4. Symlink, permissive-mode, hard-link, and disallowed-extension refusals
    // leave all targets untouched.
    use std::os::unix::fs::PermissionsExt as _;

    let target = sandbox.work().join(".wiki/real_target.txt");
    fs::write(&target, "DO_NOT_TOUCH\n")?;
    let link = sandbox.work().join(".wiki/symlink_trace.jsonl");
    symlink(&target, &link)?;
    let mut cmd4 = sandbox.command(&["search", "cobalt", "--focused", "--limit", "1", "--json"]);
    cmd4.env("WIKI_SEARCH_TRACE", &link);
    let out4 = sandbox.observe(cmd4)?;
    assert!(out4.status.success(), "{out4}");
    assert_eq!(fs::read_to_string(&target)?, "DO_NOT_TOUCH\n");

    let world_file = sandbox.work().join(".wiki/permissive.jsonl");
    fs::write(&world_file, "KEEP_PERMISSIVE\n")?;
    fs::set_permissions(&world_file, fs::Permissions::from_mode(0o644))?;
    let mut cmd5 = sandbox.command(&["search", "cobalt", "--focused", "--limit", "1", "--json"]);
    cmd5.env("WIKI_SEARCH_TRACE", &world_file);
    assert!(sandbox.observe(cmd5)?.status.success());
    assert_eq!(fs::read_to_string(&world_file)?, "KEEP_PERMISSIVE\n");

    let hard_orig = sandbox.work().join(".wiki/hard_orig.jsonl");
    let hard_alias = sandbox.work().join(".wiki/hard_alias.jsonl");
    fs::write(&hard_orig, "KEEP_HARDLINK\n")?;
    fs::set_permissions(&hard_orig, fs::Permissions::from_mode(0o600))?;
    fs::hard_link(&hard_orig, &hard_alias)?;
    let mut cmd6 = sandbox.command(&["search", "cobalt", "--focused", "--limit", "1", "--json"]);
    cmd6.env("WIKI_SEARCH_TRACE", &hard_alias);
    assert!(sandbox.observe(cmd6)?.status.success());
    assert_eq!(fs::read_to_string(&hard_orig)?, "KEEP_HARDLINK\n");

    let md_target = sandbox.work().join("p1.md");
    let md_before = fs::read_to_string(&md_target)?;
    let mut cmd7 = sandbox.command(&["search", "cobalt", "--focused", "--limit", "1", "--json"]);
    cmd7.env("WIKI_SEARCH_TRACE", &md_target);
    assert!(sandbox.observe(cmd7)?.status.success());
    assert_eq!(fs::read_to_string(&md_target)?, md_before);
    Ok(())
}

/// Verifies adaptive-stem trace decisions (missing-attribute rescue, OnDate skip,
/// no-missing-attribute skip, zero-hit vs genuine Porter match), window digest,
/// and identical stdout with tracing enabled vs disabled.
#[test]
fn search_trace_records_adaptive_stem_decisions_and_window_digest() -> TestResult {
    let sandbox = wiki(&[
        (
            "sessions/s1.md",
            "---\ntitle: Exact Orchard\nevent_date: 2026-04-10\n---\n\
             user: On April 10 I logged the orchard budget downtown.\n\
             assistant: Sounds good.\n",
        ),
        (
            "sessions/s2.md",
            "---\ntitle: Inflected Invoice\nevent_date: 2026-04-18\n---\n\
             user: I archived the harbor invoice for April.\n\
             assistant: Noted.\n",
        ),
    ])?;

    // 1. Missing attribute ("invoices" -> "invoice") rescues s2.md and produces
    // identical stdout with vs without WIKI_SEARCH_TRACE.
    let rescue_args = [
        "search",
        "orchard invoices",
        "--unit",
        "passage",
        "--blend",
        "--conversation",
        "--focused",
        "--adaptive-stem",
        "--support-aware",
        "--limit",
        "5",
        "--json",
        "--compact-json",
    ];
    let plain_out = sandbox.run(&rescue_args)?;
    assert!(plain_out.status.success(), "{plain_out}");

    let trace_rescue = sandbox.work().join(".wiki/trace_rescue.jsonl");
    let mut traced_cmd = sandbox.command(&rescue_args);
    traced_cmd.env("WIKI_SEARCH_TRACE", &trace_rescue);
    let traced_out = sandbox.observe(traced_cmd)?;
    assert!(traced_out.status.success(), "{traced_out}");
    assert_eq!(traced_out.stdout, plain_out.stdout);

    let rec: Value = serde_json::from_str(fs::read_to_string(&trace_rescue)?.trim())?;
    assert_eq!(rec["stem"]["policy"], "adaptive");
    assert!(rec["stem"]["query_ms"].as_f64().is_some());
    assert!(rec["stem"]["rescue_ms"].as_f64().is_some());
    assert_eq!(rec["stem"]["admitted_limit"], 1, "{rec}");
    let pages = rec["top_ranked_pages"].as_array().expect("pages");
    let rescued = pages
        .iter()
        .find(|p| p["porter_only"] == true)
        .expect("expected porter_only rescued page");
    assert_eq!(rescued["path"], "sessions/s2.md");
    assert!(
        rescued.get("attribute_supported").is_none(),
        "rescue-only page must not inherit positive attribute_supported: {rescued}"
    );
    assert_eq!(
        rescued["final_window_digest"]
            .as_str()
            .expect("digest")
            .len(),
        16
    );

    // 2. Protected OnDate query with exact supported evidence executes zero Porter queries.
    let trace_ondate = sandbox.work().join(".wiki/trace_ondate.jsonl");
    let mut ondate_cmd = sandbox.command(&[
        "search",
        "orchard budget yesterday",
        "--unit",
        "passage",
        "--blend",
        "--conversation",
        "--focused",
        "--adaptive-stem",
        "--temporal-intent",
        "--reference-date",
        "2026-04-11",
        "--support-aware",
        "--limit",
        "5",
        "--json",
        "--compact-json",
    ]);
    ondate_cmd.env("WIKI_SEARCH_TRACE", &trace_ondate);
    let ondate_out = sandbox.observe(ondate_cmd)?;
    assert!(ondate_out.status.success(), "{ondate_out}");
    let rec_od: Value = serde_json::from_str(fs::read_to_string(&trace_ondate)?.trim())?;
    assert_eq!(rec_od["temporal_intent"], "on_date");
    assert_eq!(rec_od["stem"]["policy"], "adaptive");
    assert_eq!(
        rec_od["stem"]["skip_reason"], "on_date_supported",
        "{rec_od}"
    );
    assert!(rec_od["stem"].get("query_ms").is_none());
    assert!(
        rec_od["timings_ms"]["open_refresh_ms"]
            .as_f64()
            .is_some_and(|v| v >= 0.0),
        "expected open_refresh_ms in timings_ms: {rec_od}"
    );
    assert!(
        rec_od["timings_ms"]["render_ms"]
            .as_f64()
            .is_some_and(|v| v >= 0.0),
        "expected render_ms in timings_ms: {rec_od}"
    );
    assert!(
        rec_od["timings_ms"]["cli_total_ms"]
            .as_f64()
            .is_some_and(|v| v >= 0.0),
        "expected cli_total_ms in timings_ms: {rec_od}"
    );

    // 3. When every requested attribute already has exact postings, Porter rescue skips.
    let trace_posted = sandbox.work().join(".wiki/trace_posted.jsonl");
    let mut posted_cmd = sandbox.command(&[
        "search",
        "orchard budget",
        "--unit",
        "passage",
        "--blend",
        "--conversation",
        "--focused",
        "--adaptive-stem",
        "--limit",
        "5",
        "--json",
        "--compact-json",
    ]);
    posted_cmd.env("WIKI_SEARCH_TRACE", &trace_posted);
    assert!(sandbox.observe(posted_cmd)?.status.success());
    let rec_posted: Value = serde_json::from_str(fs::read_to_string(&trace_posted)?.trim())?;
    assert_eq!(
        rec_posted["stem"]["skip_reason"], "no_missing_attribute",
        "{rec_posted}"
    );
    assert!(rec_posted["stem"].get("query_ms").is_none());

    // 4. Cold-index missing attribute absent from Porter index admits zero pages;
    // adding a real inflected page ("symphony") then rescues exactly that page.
    let lazy_box = wiki(&[(
        "sessions/s1.md",
        "---\ntitle: S1\nevent_date: 2024-01-10\n---\nuser: I attended jazz concerts.\nassistant: Nice.\n",
    )])?;
    let trace_none = lazy_box.work().join(".wiki/trace_none.jsonl");
    let mut none_cmd = lazy_box.command(&[
        "search",
        "concerts symphonies",
        "--unit",
        "passage",
        "--blend",
        "--conversation",
        "--focused",
        "--adaptive-stem",
        "--limit",
        "5",
        "--json",
        "--compact-json",
    ]);
    none_cmd.env("WIKI_SEARCH_TRACE", &trace_none);
    assert!(lazy_box.observe(none_cmd)?.status.success());
    let rec_none: Value = serde_json::from_str(fs::read_to_string(&trace_none)?.trim())?;
    assert!(rec_none["stem"]["query_ms"].as_f64().is_some());
    assert_eq!(rec_none["stem"]["admitted_limit"], 0, "{rec_none}");

    fs::write(
        lazy_box.work().join("sessions/s2.md"),
        "---\ntitle: S2\nevent_date: 2024-02-10\n---\nuser: The evening symphony hall was full.\nassistant: Wonderful.\n",
    )?;
    let trace_hit = lazy_box.work().join(".wiki/trace_hit.jsonl");
    let mut hit_cmd = lazy_box.command(&[
        "search",
        "concerts symphonies",
        "--unit",
        "passage",
        "--blend",
        "--conversation",
        "--focused",
        "--adaptive-stem",
        "--limit",
        "5",
        "--json",
        "--compact-json",
    ]);
    hit_cmd.env("WIKI_SEARCH_TRACE", &trace_hit);
    assert!(lazy_box.observe(hit_cmd)?.status.success());
    let rec_hit: Value = serde_json::from_str(fs::read_to_string(&trace_hit)?.trim())?;
    assert_eq!(rec_hit["stem"]["admitted_limit"], 1, "{rec_hit}");
    let hit_pages = rec_hit["top_ranked_pages"].as_array().expect("pages");
    assert!(
        hit_pages
            .iter()
            .any(|p| p["path"] == "sessions/s2.md" && p["porter_only"] == true),
        "{rec_hit}"
    );
    Ok(())
}
