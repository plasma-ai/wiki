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
    // One long order competes with many short pages that match only one term.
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
    assert_eq!(blended["summary"]["mode"], "any");
    let hits = paths(&blended);
    assert_eq!(hits[0], "orders.md");
    assert!(hits.len() > 1);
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

/// Checks that adaptive order recognizes timeline requests at word boundaries
/// and keeps the most relevant result first for reminders.
#[test]
fn adaptive_order_distinguishes_timelines_from_reminders() -> TestResult {
    let sandbox = wiki(&[
        (
            "recent.md",
            "---\nevent_date: 2024-04-01\n---\nConcurrent access.\n",
        ),
        ("early.md", "---\nevent_date: 2024-03-01\n---\nAccess.\n"),
    ])?;
    let ranked = ["recent.md", "early.md"];
    let timeline = ["early.md", "recent.md"];
    for (query, expected) in [
        ("concurrent access", ranked),
        ("concurrent access disorder", ranked),
        ("whenever concurrent access", ranked),
        ("Remind me when concurrent access began.", ranked),
        ("When did concurrent access begin?", timeline),
        ("Concurrent access, chronologically.", timeline),
    ] {
        let result = document(&sandbox, &["search", query, "--any", "--order", "adaptive"])?;
        assert_eq!(paths(&result), expected, "{query}");
    }
    let latest = document(
        &sandbox,
        &[
            "search",
            "latest concurrent access",
            "--any",
            "--order",
            "adaptive",
            "--limit",
            "1",
        ],
    )?;
    assert_eq!(paths(&latest), ["recent.md"]);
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
    // Only the search terms should stem. The tag must match exactly.
    fs::write(
        sandbox.work().join("office.md"),
        "---\ntags: [travels]\n---\nParking fees driving permits railway fares metro cards.\n",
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
        "1",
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
    let filtered = sandbox.run(&[&args[..], &["--min-score", "1"]].concat())?;
    assert_eq!(filtered.status.code(), Some(1), "{filtered}");
    Ok(())
}

/// The rare term gives the passage full support and selects the turn
/// containing the fact, even when the spelling differs from the query.
/// To outweigh "Busy harbor", "runs" must count for both "run" and "running".
#[test_case("Élan", "Élan", &[]; "capital")]
#[test_case("cafe", "Café", &[]; "accent")]
#[test_case("rail", "railway", &["--prefix"]; "prefix")]
#[test_case("run", "running", &["--stem"]; "stem")]
#[test_case("busy run running", "runs", &["--stem"]; "one spelling supports two stemmed terms")]
#[test_case("cafe", "Café", &["--stem"]; "accent with stemming")]
#[test_case("runn", "running", &["--prefix", "--stem"]; "literal prefix with stemming")]
fn support_and_focus_use_the_indexed_match(
    query: &str,
    word: &str,
    options: &[&str],
) -> TestResult {
    let answer = format!("user: Try {word}.");
    let budget = answer.chars().count().to_string();
    let log = format!("user: Busy harbor.\r\nassistant: Yes.\r\n{answer}\r\n");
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
        &budget,
        "--support-aware",
        "--min-score",
        "1",
    ];
    args.extend(options);
    let result = document(&sandbox, &args)?;
    let passage = &result["results"][0]["passages"][0];
    assert_eq!(passage["text"], answer);
    Ok(())
}

/// Checks that a short excerpt keeps the distinguishing word or identifier
/// when a generic topic appears first.
#[test_case("harbor cafe", "The harbor is under repair.", "Café beside the pier"; "folded accent")]
#[test_case("report AB/123", "The report cites an earlier report", "AB/123"; "compound identifier")]
fn focused_clipping_keeps_the_distinguishing_match(
    query: &str,
    start: &str,
    detail: &str,
) -> TestResult {
    let log = format!(
        "user: What is the reference?\r\nassistant: {start} {}{detail}.",
        "with details in the notes ".repeat(12)
    );
    let sandbox = wiki(&[
        ("log.md", &log),
        ("other.md", "Harbor tickets."),
        ("third.md", "Harbor visitors."),
    ])?;
    let result = document(
        &sandbox,
        &["search", query, "--focused", "--turn-budget", "60"],
    )?;
    let text = result["results"][0]["passages"][0]["text"]
        .as_str()
        .expect("excerpt");
    assert!(text.contains(detail), "{text}");
    Ok(())
}

/// Checks that a date range favors matching reports within the window.
/// Without a subject the same range finds every report in it.
#[test]
fn dates_rank_subject_matches_and_filter_calendar_lookups() -> TestResult {
    let sandbox = wiki(&[
        ("arrival.md", "## 2024-02-01\nFerry maintenance.\n"),
        ("dock.md", "## 2024-03-10\nFerry maintenance.\n"),
        ("repair.md", "## 2024-03-10\nBroken rudder.\n"),
        ("return.md", "## 2024-03-11\nFerry maintenance.\n"),
        ("service.md", "## 2024-04-20\nFerry maintenance.\n"),
    ])?;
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
        let hits = paths(&result);
        assert_eq!(hits[0], best, "{query}");
        assert!(hits.contains(&"arrival.md"), "{query}");
        assert!(!hits.contains(&"repair.md"), "{query}");
    }

    let range = "between 2024-03-10 and 2024-03-11";
    let ferry = search(&format!("ferry {range}"))?;
    let hits = paths(&ferry);
    assert!(
        hits[..2].contains(&"dock.md") && hits[..2].contains(&"return.md"),
        "{ferry}"
    );
    assert!(!hits.contains(&"repair.md"));
    for (query, expected) in [
        (range, &["dock.md", "repair.md", "return.md"][..]),
        ("on March 10, 2024", &["dock.md", "repair.md"]),
    ] {
        let calendar = search(query)?;
        let mut reports = paths(&calendar);
        reports.sort_unstable();
        assert_eq!(reports, expected, "{query}");
    }
    Ok(())
}

/// Many sessions mention the same person. Favor the one containing
/// the requested fact within the caller's budget.
#[test]
fn a_specific_fact_survives_repeated_names_and_a_shared_budget() -> TestResult {
    const SESSIONS: usize = 16;
    const DAYS: usize = 12;
    const CONTEXT_CHARS: usize = 2_000;

    let sandbox = Sandbox::wiki()?;
    let mut log = String::new();
    for day in 1..=DAYS {
        log.push_str(&format!(
            "## Day {day}\nuser: Morgan revisited the harbor.\nassistant: Ships are on time.\n"
        ));
    }
    for session in 1..SESSIONS {
        fs::write(sandbox.work().join(format!("log{session:02}.md")), &log)?;
    }
    log.push_str("## Found\nuser: Morgan leased locker 42.\nassistant: The combination is stored in the office.\n");
    let last = format!("log{SESSIONS:02}.md");
    fs::write(sandbox.work().join(&last), log)?;
    // Let every daily entry and the extra locker report compete for the same budget.
    let candidates = SESSIONS * DAYS + 1;
    let result = document(
        &sandbox,
        &[
            "search",
            "Morgan locker 42",
            "--any",
            "--support-aware",
            "--focused",
            "--context-budget",
            &CONTEXT_CHARS.to_string(),
            "--limit",
            &SESSIONS.to_string(),
            "--candidates",
            &candidates.to_string(),
        ],
    )?;
    let hits = result["results"].as_array().expect("results");
    assert_eq!(hits.len(), SESSIONS);
    assert_eq!(hits[0]["path"], last);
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
    assert!(total <= CONTEXT_CHARS, "{total}");
    Ok(())
}

/// Checks that adding an unrelated page cannot impose a smaller limit
/// when only the person's name matches.
#[test]
fn support_aware_ranking_keeps_the_requested_number_of_hits() -> TestResult {
    const REPORTS: usize = 12;
    let sandbox = Sandbox::wiki()?;
    for index in 0..REPORTS {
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
                &REPORTS.to_string(),
            ],
        )
    };
    let before = search()?;
    assert_eq!(paths(&before).len(), REPORTS);
    fs::write(sandbox.work().join("other.md"), "Landscape painting.\n")?;
    assert_eq!(paths(&search()?), paths(&before));
    Ok(())
}

/// Checks that mixed contractions, compounds, non-ASCII words, prefixes and
/// queries crossing the 32-word WordGroups boundary keep exact term weighting,
/// positive attribute support, source coordinates and focused turn selection.
#[test_case("busy I'm run running", "runs", &["--stem"]; "contraction with two stemmed terms")]
#[test_case("O’Neil well-known A_B Café run", "Café running", &["--stem"]; "punctuation accent and stem")]
#[test_case("I'm well-known ticket runn", "well-known ticket running", &["--prefix", "--stem"]; "contraction compound and final prefix")]
fn mixed_complete_and_exceptional_terms_preserve_focus_and_support(
    query: &str,
    answer_terms: &str,
    options: &[&str],
) -> TestResult {
    let answer = format!("user: Check {answer_terms} today.");
    let budget = answer.chars().count().to_string();
    let log = format!("user: Busy harbor.\r\nassistant: Yes.\r\n{answer}\r\n");
    let sandbox = wiki(&[
        ("logs/chat.md", &log),
        ("other.md", "Harbor tickets."),
        ("third.md", "Harbor visitors."),
        ("fourth.md", "Harbor schedule."),
    ])?;
    let full_query = format!("harbor {query}");
    let mut args = vec![
        "search",
        &full_query,
        "logs",
        "--any",
        "--focused",
        "--turn-budget",
        &budget,
        "--support-aware",
        "--min-score",
        "1",
    ];
    args.extend(options);
    let result = document(&sandbox, &args)?;
    assert_eq!(paths(&result), ["logs/chat.md"]);
    let hit = &result["results"][0];
    assert_eq!(hit["normalized_score"], 1.0);
    let passage = &hit["passages"][0];
    assert_eq!(passage["text"], answer);
    assert_eq!(passage["line_start"], 3);
    assert_eq!(passage["line_end"], 3);
    Ok(())
}

/// Checks that grouping across the 32-word WordGroups chunk boundary with
/// interspersed absent and exceptional terms preserves exact turn selection.
#[test]
fn grouped_words_crossing_chunk_boundary_keep_exact_selection() -> TestResult {
    let answer = "user: Final zymurgy lantern arrived.";
    let budget = answer.chars().count().to_string();
    let log = format!("user: Busy harbor.\r\nassistant: Yes.\r\n{answer}\r\n");
    let sandbox = wiki(&[
        ("logs/chat.md", &log),
        ("other.md", "Harbor tickets."),
        ("third.md", "Harbor visitors."),
    ])?;
    // 35 complete ASCII words (32 absent padding words + harbor + zymurgy + lantern)
    // interspersed with an apostrophe term so multiple 32-word groups are formed.
    let padding: Vec<_> = (0..32).map(|i| format!("absentword{i}")).collect();
    let query = format!("harbor I'm {} zymurgy lantern", padding.join(" "));
    let result = document(
        &sandbox,
        &[
            "search",
            &query,
            "logs",
            "--any",
            "--stem",
            "--focused",
            "--turn-budget",
            &budget,
            "--support-aware",
            "--min-score",
            "1",
        ],
    )?;
    assert_eq!(paths(&result), ["logs/chat.md"]);
    let passage = &result["results"][0]["passages"][0];
    assert_eq!(passage["text"], answer);
    assert_eq!(passage["line_start"], 3);
    assert_eq!(passage["line_end"], 3);
    Ok(())
}

/// Checks that an attribute absent from the whole index still marks candidates
/// unsupported rather than treating zero-posting attributes as "no attributes".
#[test]
fn absent_attribute_still_penalizes_candidates() -> TestResult {
    let sandbox = wiki(&[
        ("one.md", "Morgan delivered cargo.\n"),
        ("two.md", "Morgan reviewed routes.\n"),
        ("three.md", "Morgan checked schedules.\n"),
    ])?;
    let plain = document(&sandbox, &["search", "Morgan", "--any", "--support-aware"])?;
    let missing = document(
        &sandbox,
        &["search", "Morgan xylophone", "--any", "--support-aware"],
    )?;
    let plain_score = plain["results"][0]["score"].as_f64().expect("score");
    let missing_score = missing["results"][0]["score"].as_f64().expect("score");
    assert!(
        missing_score < plain_score,
        "absent attribute should penalize score: {missing_score} >= {plain_score}"
    );
    Ok(())
}
