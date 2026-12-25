//! Ranking and evidence selection across several retrieval methods.

use std::fs;

use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::retrieval::wiki;

/// A match for all terms after stemming is enough to stop a relaxed
/// search. Blending can include partial matches, ranked below it.
#[test]
fn strict_stemmed_matches_precede_partial_matches() -> TestResult {
    let orders = format!("Purchasing supplies. {}\n", "information ".repeat(230));
    let sandbox = wiki(&[("orders.md", &orders)])?;
    for index in 0..12 {
        fs::write(
            sandbox.work().join(format!("list{index}.md")),
            "Supplies.\n",
        )?;
        fs::write(
            sandbox.work().join(format!("plan{index}.md")),
            "Purchasing.\n",
        )?;
    }
    let search = |mode: &str| document(&sandbox, &["search", "purchased supplies", "--stem", mode]);
    let strict = search("--relaxed")?;
    assert_eq!(strict["summary"]["mode"], "all");
    assert_eq!(paths(&strict), ["orders.md"]);

    let blended = search("--blend")?;
    assert_eq!(paths(&blended)[0], "orders.md");
    assert!(paths(&blended).len() > 1);
    let direct = document(
        &sandbox,
        &["search", "purchasing supplies", "--blend", "--limit", "1"],
    )?;
    assert_eq!(paths(&direct), ["orders.md"]);
    // The same page ranks first in both methods when the spelling is exact.
    let filtered = document(
        &sandbox,
        &[
            "search",
            "purchasing supplies",
            "--stem",
            "--blend",
            "--min-score",
            "1",
        ],
    )?;
    assert_eq!(paths(&filtered), ["orders.md"]);
    Ok(())
}

/// Checks that a long log cannot hide another match's link and that
/// linked evidence ranks below direct hits in both score fields.
#[test]
fn a_long_log_cannot_hide_a_link_from_another_match() -> TestResult {
    let log = "## Entry\nFerry ferry ferry.\n".repeat(31);
    let sandbox = wiki(&[
        ("log.md", &log),
        ("booking.md", "Buy ferry tickets at [[harbor]].\n"),
        ("harbor.md", "The office closes at noon.\n"),
    ])?;
    let result = document(
        &sandbox,
        &["search", "ferry", "--hops", "1", "--candidates", "1000"],
    )?;
    assert_eq!(paths(&result), ["log.md", "booking.md", "harbor.md"]);
    let hits = result["results"].as_array().expect("results");
    for key in ["score", "normalized_score"] {
        let scores: Vec<_> = hits
            .iter()
            .map(|hit| hit[key].as_f64().expect("score"))
            .collect();
        assert!(scores.windows(2).all(|pair| pair[0] > pair[1]), "{result}");
    }
    Ok(())
}

/// Checks that adaptive ordering recognizes words and prefixes only at word boundaries.
#[test]
fn adaptive_order_ignores_time_cues_inside_words() -> TestResult {
    let sandbox = wiki(&[
        (
            "recent.md",
            "---\nevent_date: 2024-04-01\n---\nConcurrent access.\n",
        ),
        ("early.md", "---\nevent_date: 2024-03-01\n---\nAccess.\n"),
    ])?;
    for query in [
        "concurrent access",
        "concurrent access disorder",
        "whenever concurrent access",
    ] {
        let result = document(&sandbox, &["search", query, "--any", "--order", "adaptive"])?;
        assert_eq!(paths(&result), ["recent.md", "early.md"], "{query}");
    }
    let timeline = document(
        &sandbox,
        &[
            "search",
            "Concurrent access, chronologically.",
            "--any",
            "--order",
            "adaptive",
        ],
    )?;
    assert_eq!(paths(&timeline), ["early.md", "recent.md"]);
    Ok(())
}

/// Repeated clauses and the comma in a date should not crowd a
/// distinct topic out of a short list of results.
#[test]
fn comparison_covers_distinct_topics_within_the_selected_tag() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    for (file, topic) in [
        ("permits.md", "Driving permits"),
        ("duplicate.md", "Driving permits"),
        ("fees.md", "Parking fee"),
        ("rail.md", "Railway fare"),
        ("metro.md", "Metro card"),
    ] {
        fs::write(
            sandbox.work().join(file),
            format!("---\ntags: [travel]\n---\n{topic}\n"),
        )?;
    }
    fs::write(
        sandbox.work().join("office.md"),
        "---\ntags: [work]\n---\nParking fees driving permits railway fares metro cards.\n",
    )?;
    let result = document(
        &sandbox,
        &[
            "search",
            "Driving permits on March 1, 2024, parking fees, parking fees, railway fares and metro cards",
            "--facets",
            "--stem",
            "--tag",
            "travel",
            "--limit",
            "4",
        ],
    )?;
    let hits = paths(&result);
    assert_eq!(hits.len(), 4, "{result}");
    for topic in ["fees.md", "rail.md", "metro.md"] {
        assert!(hits.contains(&topic), "{result}");
    }
    assert!(
        hits.contains(&"permits.md") || hits.contains(&"duplicate.md"),
        "{result}"
    );
    Ok(())
}

/// Both pages match only a facet. Clipping needs the expression that
/// found each page, including the prefix on the last query term.
#[test_case("ferry and railway", &[]; "exact")]
#[test_case("ferry and rail", &["--prefix"]; "prefix")]
#[test_case("ferries and railway", &["--stem"]; "stem")]
fn clipped_facets_keep_the_matches(query: &str, options: &[&str]) -> TestResult {
    let lead = "Earlier background. ".repeat(40);
    let sandbox = wiki(&[
        ("boat.md", &format!("{lead}Take the ferry.")),
        ("train.md", &format!("{lead}Take the railway.")),
        ("other.md", "Buy a ferryboat."),
    ])?;
    let mut args = vec!["search", query, "--facets", "--turn-budget", "70"];
    args.extend(options);
    let result = document(&sandbox, &args)?;
    let mut hits = paths(&result);
    hits.sort_unstable();
    assert_eq!(hits, ["boat.md", "train.md"]);
    for hit in result["results"].as_array().expect("results") {
        let text = hit["passages"][0]["text"].as_str().expect("excerpt");
        assert!(
            text.contains("Take the ferry") || text.contains("Take the railway"),
            "{hit}"
        );
    }
    Ok(())
}

/// A similar English inflection is never support unless stemming is enabled.
#[test]
fn support_requires_a_tokenizer_match() -> TestResult {
    let sandbox = wiki(&[
        ("log.md", "Harbor gardening."),
        ("other.md", "Harbor tickets."),
        ("third.md", "Harbor visitors."),
    ])?;
    let args = [
        "search",
        "harbor garden",
        "--any",
        "--support-aware",
        "--min-score",
        "0.75",
    ];
    let result = sandbox.run(&args)?;
    assert_eq!(result.status.code(), Some(1), "{result}");
    let stemmed = document(&sandbox, &[&args[..], &["--stem"]].concat())?;
    assert_eq!(paths(&stemmed), ["log.md"]);
    Ok(())
}

/// A section can be in range even when the only mention of the
/// requested fact is in a title outside that range.
#[test_case("event_date: 2024-07-01", "--before", "2024-02-01"; "later title")]
#[test_case("created: 2023-12-01", "--after", "2024-01-01"; "earlier title")]
#[test_case("", "--as-of", "2024-02-01"; "undated title")]
fn support_requires_an_eligible_title(date: &str, bound: &str, cutoff: &str) -> TestResult {
    let log = format!("---\ntitle: Café\n{date}\n---\n## 2024-01-15\nFerry boarding.\n");
    let sandbox = wiki(&[
        ("log.md", &log),
        ("other.md", "Ferry tickets."),
        ("third.md", "Ferry visitors."),
    ])?;
    let args = [
        "search",
        "ferry cafe",
        "--any",
        bound,
        cutoff,
        "--support-aware",
    ];
    let result = document(&sandbox, &args)?;
    assert_eq!(paths(&result), ["log.md"]);
    let filtered = sandbox.run(&[&args[..], &["--min-score", "0.75"]].concat())?;
    assert_eq!(filtered.status.code(), Some(1), "{filtered}");
    Ok(())
}

/// The rare term gives the passage full support and selects the turn
/// containing the fact, even when the spelling differs from the query.
#[test_case("Élan", "Élan", &[]; "capital")]
#[test_case("cafe", "Café", &[]; "accent")]
#[test_case("rail", "railway", &["--prefix"]; "prefix")]
#[test_case("run", "running", &["--stem"]; "stem")]
#[test_case("cafe", "Café", &["--stem"]; "accent with stemming")]
#[test_case("runn", "running", &["--prefix", "--stem"]; "literal prefix with stemming")]
fn support_and_focus_use_the_indexed_match(
    query: &str,
    word: &str,
    options: &[&str],
) -> TestResult {
    let log = format!("user: Busy harbor.\r\nassistant: Yes.\r\nuser: Try {word}.\r\n");
    let sandbox = wiki(&[
        ("logs/chat.md", &log),
        ("other.md", "Harbor tickets."),
        ("third.md", "Harbor visitors."),
    ])?;
    let query = format!("harbor {query}");
    let mut args = vec![
        "search",
        &query,
        "logs",
        "--any",
        "--focused",
        "--turn-budget",
        "24",
        "--support-aware",
        "--min-score",
        "1",
    ];
    args.extend(options);
    let result = document(&sandbox, &args)?;
    let passage = &result["results"][0]["passages"][0];
    assert_eq!(passage["text"], format!("user: Try {word}."));
    Ok(())
}

/// Checks that a calendar lookup does not broaden to other days in the same year.
#[test]
fn a_calendar_lookup_matches_the_full_date() -> TestResult {
    let sandbox = wiki(&[
        ("log.md", "## 2024-03-10\nRepairs completed.\n"),
        ("next.md", "## 2024-03-11\nService resumed.\n"),
    ])?;
    let result = document(
        &sandbox,
        &["search", "on March 10, 2024", "--any", "--temporal-intent"],
    )?;
    assert_eq!(paths(&result), ["log.md"]);
    Ok(())
}

/// A calendar window favors events in that window. An explicit
/// historical cutoff excludes later statements altogether.
#[test]
fn date_windows_rank_matches_and_cutoffs_exclude_later_events() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    for (path, date, text) in [
        ("arrival.md", "2024-02-01", "Ferry maintenance."),
        ("dock.md", "2024-03-10", "Ferry maintenance."),
        ("repair.md", "2024-03-10", "Broken rudder."),
        ("return.md", "2024-03-11", "Ferry maintenance."),
        ("service.md", "2024-04-20", "Ferry maintenance."),
    ] {
        fs::write(
            sandbox.work().join(path),
            format!("---\nevent_date: '{date}'\n---\n{text}\n"),
        )?;
    }
    let search = |query: &str| {
        document(
            &sandbox,
            &["search", query, "--reference-date", "2024-04-21", "--any"],
        )
    };
    for (query, best) in [
        ("ferry on 2024-03-11", "return.md"),
        ("ferry in the past week", "service.md"),
        ("ferry after 2024-04-01", "service.md"),
    ] {
        let result = search(query)?;
        assert_eq!(paths(&result)[0], best, "{query}: {result}");
        assert!(paths(&result).contains(&"arrival.md"), "{query}: {result}");
    }

    let range = search("ferry between 2024-03-10 and 2024-03-11")?;
    let hits = paths(&range);
    assert!(
        hits[..2].contains(&"dock.md") && hits[..2].contains(&"return.md"),
        "{range}"
    );
    assert!(!hits.contains(&"repair.md"), "{range}");

    // Asking for the period alone includes every report in it.
    let calendar = search("between 2024-03-10 and 2024-03-11")?;
    let mut reports = paths(&calendar);
    reports.sort_unstable();
    assert_eq!(reports, ["dock.md", "repair.md", "return.md"]);

    let absent = sandbox.run(&["search", "avalanche on March 10, 2024", "--temporal-intent"])?;
    assert_eq!(absent.status.code(), Some(1), "{absent}");
    assert_eq!(absent.stdout, "");

    for query in [
        "ferry as of 2024-03-10",
        "ferry before the move on 2024-03-10",
    ] {
        let result = search(query)?;
        let mut hits = paths(&result);
        hits.sort_unstable();
        assert_eq!(hits, ["arrival.md", "dock.md"], "{query}: {result}");
    }
    Ok(())
}

/// Many sessions mention the same person. Favor the one containing
/// the requested fact within the caller's budget.
#[test]
fn a_specific_fact_survives_repeated_names_and_a_shared_budget() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let mut log = String::new();
    for day in 1..=12 {
        log.push_str(&format!(
            "## Day {day}\nuser: Morgan revisited the harbor.\nassistant: Ships are on time.\n"
        ));
    }
    for session in 1..16 {
        fs::write(sandbox.work().join(format!("log{session:02}.md")), &log)?;
    }
    log.push_str("## Found\nuser: Morgan leased locker 42.\nassistant: The combination is stored in the office.\n");
    fs::write(sandbox.work().join("log16.md"), log)?;
    let result = document(
        &sandbox,
        &[
            "search",
            "Morgan locker 42",
            "--any",
            "--support-aware",
            "--focused",
            "--context-budget",
            "2000",
            "--limit",
            "16",
            "--candidates",
            "240",
        ],
    )?;
    let hits = result["results"].as_array().expect("results");
    assert_eq!(hits.len(), 16);
    assert_eq!(hits[0]["path"], "log16.md");
    let passages = hits[0]["passages"].as_array().expect("passages");
    assert!(
        passages.iter().any(|passage| {
            passage["text"]
                .as_str()
                .expect("text")
                .contains("locker 42")
        }),
        "{}",
        hits[0]
    );
    let total = hits
        .iter()
        .flat_map(|hit| hit["passages"].as_array().expect("passages"))
        .map(|passage| passage["text"].as_str().expect("text").chars().count())
        .sum::<usize>();
    assert!(total <= 2_000, "{total}");
    Ok(())
}

/// Checks that adding an unrelated page cannot impose a smaller limit
/// when only the person's name matches.
#[test]
fn support_aware_ranking_keeps_the_requested_number_of_hits() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    for index in 0..12 {
        fs::write(
            sandbox.work().join(format!("log{index}.md")),
            "Morgan delivered cargo.\n",
        )?;
    }
    let search = || {
        document(
            &sandbox,
            &[
                "search",
                "Morgan passport",
                "--any",
                "--support-aware",
                "--limit",
                "12",
            ],
        )
    };
    let before = search()?;
    assert_eq!(paths(&before).len(), 12);
    fs::write(sandbox.work().join("other.md"), "Landscape painting.\n")?;
    assert_eq!(paths(&search()?), paths(&before));
    Ok(())
}
