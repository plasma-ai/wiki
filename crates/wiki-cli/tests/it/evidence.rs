//! Date limits and output budgets on search evidence.

use std::fs;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;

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

/// Checks that metadata coordinates locate the source even when the index
/// joins several values or folds a multiline field.
#[test]
fn metadata_spans_refer_to_source_lines() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let source = "---\r\nname: Café\r\ntitle: Glacier\r\ndesc: |\r\n  Winter\r\n  forecast\r\n---\r\n# Notes\r\n## Ferry";
    fs::write(sandbox.work().join("harbor.md"), source)?;
    for (query, first, last, excerpt) in [
        ("title:cafe", 2, 2, "name: Café"),
        ("title:glacier", 3, 3, "title: Glacier"),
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
