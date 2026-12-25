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
