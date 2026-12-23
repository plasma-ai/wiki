//! Ranking and evidence selection across several retrieval methods.

use std::fs;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::retrieval::wiki;

/// A match for all terms after stemming is enough to stop a relaxed
/// search. Blending can include partial matches, ranked below it.
#[test]
fn strict_stemmed_matches_precede_partial_matches() -> TestResult {
    let sandbox = wiki(&[
        ("orders.md", "Purchasing supplies.\n"),
        ("list.md", "Supplies.\n"),
    ])?;
    let search = |mode: &str| document(&sandbox, &["search", "purchased supplies", "--stem", mode]);
    let strict = search("--relaxed")?;
    assert_eq!(strict["summary"]["mode"], "all");
    assert_eq!(paths(&strict), ["orders.md"]);

    let blended = search("--blend")?;
    assert_eq!(paths(&blended), ["orders.md", "list.md"]);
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
/// the requested fact and avoid flooding the caller with name-only hits
/// when the fact is missing.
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
    let search = |query: &str| {
        document(
            &sandbox,
            &[
                "search",
                query,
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
        )
    };
    let result = search("Morgan locker 42")?;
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

    let missing = search("Morgan passport")?;
    assert!(paths(&missing).len() < hits.len(), "{missing}");
    Ok(())
}
