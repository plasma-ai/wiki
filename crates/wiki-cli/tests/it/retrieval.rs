//! Search modes, source locations and excerpts from live and saved pages.

use std::fs;

use serde_json::json;
use test_case::test_case;

use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::retrieval::wiki;

/// Checks that relaxed search broadens only an unsuccessful query and retains the scope and tag.
#[test]
fn relaxed_search_preserves_strict_results_and_filters() -> TestResult {
    let sandbox = wiki(&[
        ("ops/log.md", "---\ntags: [work]\n---\nUnusual telemetry.\n"),
        ("ops/note.md", "---\ntags: [home]\n---\nWeird telemetry.\n"),
        ("other.md", "---\ntags: [work]\n---\nWeird.\n"),
    ])?;
    let query = "weird OR unusual telemetry";
    let strict = sandbox.run(&["search", query, "ops"])?;
    assert_eq!(strict.status.code(), Some(1), "{strict}");
    assert_eq!(strict.stdout, "");
    assert_eq!(strict.stderr, "No matches found.\n");

    let relaxed = document(
        &sandbox,
        &["search", query, "ops", "--relaxed", "--tag", "work"],
    )?;
    assert_eq!(paths(&relaxed), ["ops/log.md"]);
    let any = document(&sandbox, &["search", query, "ops", "--any"])?;
    let mut hits = paths(&any);
    hits.sort_unstable();
    assert_eq!(hits, ["ops/log.md", "ops/note.md"]);

    let strict = document(&sandbox, &["search", "unusual telemetry"])?;
    assert_eq!(paths(&strict), ["ops/log.md"]);
    let relaxed = document(&sandbox, &["search", "unusual telemetry", "--relaxed"])?;
    assert_eq!(strict, relaxed);
    Ok(())
}

/// Checks that punctuation on a stopword adds neither a hit nor a term to cover.
#[test_case("Which ferry is it?", "--any"; "trailing punctuation")]
#[test_case("“Who” booked the ferry?", "--relaxed"; "quoted word")]
fn punctuation_does_not_turn_a_stopword_into_a_search_term(query: &str, mode: &str) -> TestResult {
    let sandbox = wiki(&[
        ("trip.md", "Booked the ferry.\n"),
        ("other.md", "Who is it?\n"),
    ])?;
    let args = ["search", query, mode];
    let result = document(&sandbox, &args)?;
    assert_eq!(paths(&result), ["trip.md"]);
    let filtered = document(&sandbox, &[&args[..], &["--min-score", "1"]].concat())?;
    assert_eq!(filtered, result);
    Ok(())
}

/// Checks that raw passage queries can target a heading and require a tag in the same search.
#[test]
fn raw_passage_search_combines_heading_and_tag() -> TestResult {
    let sandbox = wiki(&[
        (
            "forecast.md",
            "---\ntags: [sea]\n---\n## Ice\nThin sheets.\n",
        ),
        ("menu.md", "---\ntags: [food]\n---\n## Ice\nCrushed.\n"),
        (
            "ship.md",
            "---\ntags: [sea]\n---\n## Ferry\nWatch for ice.\n",
        ),
    ])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "--unit",
            "passage",
            "--raw",
            "heading:ice",
            "--tag",
            "sea",
        ],
    )?;
    assert_eq!(paths(&result), ["forecast.md"]);
    Ok(())
}

/// Checks that a search passage can be read back by byte offset or physical line number.
#[test]
fn section_coordinates_refer_to_original_crlf_bytes() -> TestResult {
    // The private-use characters in the source must survive highlighting.
    let source = "## [2024-02-10] Workshop\r\nTry the \u{E000}«old»\u{E001} brass lathe.";
    let page = format!(
        "---\r\ntitle: Café\r\nevent_date: '2024-01-01'\r\n---\r\n\
         {source}\r\n## Notes\r\nBuy gloves.\r\n"
    );
    let sandbox = wiki(&[("log.md", &page)])?;
    let args = [
        "search",
        "brass",
        "--section",
        "--with-heading",
        "--show-meta",
    ];
    let result = document(&sandbox, &args)?;
    let hit = &result["results"][0];
    assert_eq!(hit["meta"]["event_date"], "2024-01-01");
    let section = &hit["passages"][0];
    assert_eq!(section["heading"], "## [2024-02-10] Workshop");
    assert_eq!(section["heading_line"], 5);
    assert_eq!(section["event_date"], "2024-02-10");
    assert_eq!(section["line_start"], 5);
    assert_eq!(section["line_end"], 6);
    let start = usize::try_from(section["byte_start"].as_u64().expect("byte_start"))?;
    let end = usize::try_from(section["byte_end"].as_u64().expect("byte_end"))?;
    assert_eq!(&page[start..end], source);
    assert_eq!(section["text"], source.replace("\r\n", "\n"));
    let range = format!("{}:{}", section["line_start"], section["line_end"]);
    let read = document(&sandbox, &["read", "--range", "log.md", &range])?;
    assert_eq!(read["results"][0]["text"], section["text"]);

    let output = sandbox.run(&args)?;
    assert!(output.status.success(), "{output}");
    assert!(
        output.stdout.ends_with(concat!(
            "log.md  [2024-01-01]  Café\n",
            "         L5-6 [2024-02-10]  5: ## [2024-02-10] Workshop\n",
            "         ## [2024-02-10] Workshop\n",
            "         Try the \u{E000}«old»\u{E001} brass lathe.\n",
        )),
        "{output}"
    );
    Ok(())
}

/// Passage hits cite the matching field, including when the live page has gone away.
#[test]
fn metadata_is_evidence_in_its_own_right() -> TestResult {
    let source = "---\r\nname: Shuttle\r\ntitle: Ferry\r\ntags: [boats]\r\ndesc: Island crossings\r\n---\r\n";
    let sandbox = wiki(&[("timing.md", source)])?;
    let saved = sandbox.run(&["update", "--snapshot"])?;
    assert!(saved.status.success(), "{saved}");
    let id = saved.stdout.strip_suffix('\n').expect("snapshot ID");
    fs::remove_file(sandbox.work().join("timing.md"))?;
    for (term, field, line) in [
        ("shuttle", "title", 2),
        ("ferry", "title", 3),
        ("boats", "tags", 4),
        ("island", "desc", 5),
        ("timing", "title", 1),
    ] {
        let result = document(
            &sandbox,
            &["search", term, "--snapshot", id, "--neighbors", "1"],
        )?;
        let passages = result["results"][0]["passages"]
            .as_array()
            .expect("passages");
        assert_eq!(passages.len(), 1);
        let hit = &passages[0];
        assert_eq!(hit["match_field"], field);
        assert_eq!(hit["line_start"], line);
        assert_eq!(hit["line_end"], line);
        let start = usize::try_from(hit["byte_start"].as_u64().expect("start"))?;
        let end = usize::try_from(hit["byte_end"].as_u64().expect("end"))?;
        if term == "timing" {
            assert_eq!((start, end), (0, 0));
        } else {
            assert_eq!(
                &source[start..end],
                source.lines().nth(line - 1).expect("field")
            );
        }
    }
    Ok(())
}

/// A distinct description and both sections can match. If a second page
/// ties for the only candidate slot, the earlier path wins even when added last.
#[test]
fn a_new_page_can_win_a_tie_at_the_candidate_limit() -> TestResult {
    let schedule = "---\ndesc: Ferry timetable\n---\n\
                    ## Monday\nFerry at noon.\n## Sunday\nFerry at dawn.\n";
    let sandbox = wiki(&[("west.md", schedule)])?;
    let first = document(
        &sandbox,
        &["search", "ferry", "--unit", "passage", "--passages", "3"],
    )?;
    let mut passages: Vec<_> = first["results"][0]["passages"]
        .as_array()
        .expect("passages")
        .iter()
        .map(|passage| passage["text"].as_str().expect("text"))
        .collect();
    passages.sort_unstable();
    assert_eq!(
        passages,
        [
            "## Monday\nFerry at noon.",
            "## Sunday\nFerry at dawn.",
            "Ferry timetable"
        ]
    );

    fs::write(sandbox.work().join("east.md"), schedule)?;
    let capped = document(
        &sandbox,
        &["search", "ferry", "--unit", "passage", "--candidates", "1"],
    )?;
    assert_eq!(paths(&capped), ["east.md"]);
    Ok(())
}

/// Checks that quoting a passage in the description cannot break a tie between identical passages.
#[test]
fn a_quoted_passage_keeps_its_own_rank() -> TestResult {
    let body = "Island ferry departs at noon.";
    let quoted = format!("---\ndesc: Island ferry\n---\n{body}\n");
    let sandbox = wiki(&[("east.md", &format!("{body}\n")), ("west.md", &quoted)])?;
    for candidates in ["2", "3"] {
        let args = ["search", "ferry", "--stem", "--candidates", candidates];
        let result = document(&sandbox, &args)?;
        assert_eq!(paths(&result), ["east.md", "west.md"]);
        assert_eq!(result["results"][1]["passages"][0]["text"], body);
    }
    Ok(())
}

/// The reader gets the passage that continues a quoted description,
/// even with room for only one candidate.
#[test]
fn a_repeated_description_keeps_the_rest_of_the_passage() -> TestResult {
    let sandbox = wiki(&[(
        "trip.md",
        "---\ndesc: Island ferry\nevent_date: 2024-01-01\n---\n\
         ## 2024-04-01\nIsland ferry departs at noon.\n",
    )])?;
    let saved = sandbox.run(&["update", "--snapshot"])?;
    assert!(saved.status.success(), "{saved}");
    let id = saved.stdout.strip_suffix('\n').expect("snapshot ID");
    let search = |options: &[&str]| {
        let mut args = vec!["search", "--snapshot", id];
        args.extend_from_slice(options);
        document(&sandbox, &args)
    };
    for candidates in ["1", "10"] {
        let result = search(&["ferry", "--any", "--stem", "--candidates", candidates])?;
        let passages = result["results"][0]["passages"]
            .as_array()
            .expect("passages");
        assert_eq!(passages.len(), 1);
        assert_eq!(
            passages[0]["text"],
            "## 2024-04-01\nIsland ferry departs at noon."
        );
        assert_eq!(passages[0]["event_date"], "2024-04-01");
    }

    // An excluded passage cannot replace a match in the description.
    for args in [
        &["ferry", "--before", "2024-02-01"][..],
        &["--raw", "desc:ferry"],
    ] {
        let result = search(args)?;
        let hit = &result["results"][0]["passages"][0];
        assert_eq!(hit["match_field"], "desc");
        assert_eq!(hit["text"], "Island ferry");
    }
    Ok(())
}

/// Each highlighted word must survive at the same position in a copy.
/// The passage can have extra matches or contain more than one copy.
#[test_case("invoice 15", "Paid\0invoice 150 on Friday.", "invoice")]
#[test_case("invoice 15", "Paid\0invoice 150 on Friday.", "invoice 150")]
#[test_case("15 15", "215 15 15", "15")]
fn a_matching_copy_uses_one_passage(desc: &str, body: &str, query: &str) -> TestResult {
    let source = format!("---\ndesc: {desc}\n---\n{body}\n");
    let sandbox = wiki(&[("bill.md", &source)])?;
    let result = document(&sandbox, &["search", query, "--any", "--stem"])?;
    let hits = result["results"][0]["passages"]
        .as_array()
        .expect("passages");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0]["text"], body);
    Ok(())
}

/// Checks that a stemmed copy and a truncated number keep their own matches and ranks.
#[test]
fn each_description_uses_its_own_matches() -> TestResult {
    let notice = "\u{E000}«Notice»\u{E001} Gates opened at noon.";
    let gates = format!("---\ndesc: Gates opened\n---\n{notice}\n");
    let sandbox = wiki(&[
        ("ops/arrival.md", &gates),
        (
            "ops/bill.md",
            "---\ndesc: Café 15\n---\nCafé 150 on Friday.\n",
        ),
        (
            "other.md",
            "---\ndesc: Café 15\n---\nCafé 15 opened at noon.\n",
        ),
    ])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "cafe 15 open",
            "ops",
            "--any",
            "--stem",
            "--candidates",
            "2",
        ],
    )?;
    assert_eq!(paths(&result), ["ops/bill.md", "ops/arrival.md"]);
    let hits = &result["results"];
    assert_eq!(hits[0]["passages"][0]["text"], "Café 15");
    assert_eq!(hits[1]["passages"][0]["text"], notice);
    Ok(())
}

/// A longer number in the body cannot replace the requested number.
#[test]
fn a_truncated_number_can_match_the_description_alone() -> TestResult {
    let source = "---\ndesc: invoice 15\n---\nPaid\0invoice 150 on Friday.\n";
    let sandbox = wiki(&[("bill.md", source)])?;
    let args = [
        "search",
        "invoice 15",
        "--any",
        "--stem",
        "--candidates",
        "1",
    ];
    let result = document(&sandbox, &args)?;
    assert_eq!(result["results"][0]["passages"][0]["text"], "invoice 15");
    Ok(())
}

/// Checks that a higher-ranked match elsewhere in a passage cannot hide a full copy.
#[test]
fn a_later_copy_can_preserve_all_description_matches() -> TestResult {
    let paid = "## Paid\nInvoice 15 was paid by check on Friday after the review.";
    let due = "## Due\nInvoice 150 costs 15.\n".repeat(600);
    let source = format!("---\ndesc: Invoice 15\n---\n{due}{paid}\n");
    let sandbox = wiki(&[("bill.md", &source)])?;
    let result = document(
        &sandbox,
        &["search", "invoice 15", "--stem", "--candidates", "1"],
    )?;
    assert_eq!(result["results"][0]["passages"][0]["text"], paid);
    Ok(())
}

/// A page tag filters the results even when the page title postdates the requested evidence.
#[test_case("--stem"; "stemmed")]
#[test_case("--conversation"; "conversation")]
fn a_later_title_cannot_supply_an_earlier_match(mode: &str) -> TestResult {
    let sandbox = wiki(&[(
        "log.md",
        "---\ntitle: Cancelled\nevent_date: 2024-07-01\ntags: [sea]\n---\n## 2024-01-01\nFerry boarding.\n",
    )])?;
    let search = |query: &str| {
        sandbox.run(&[
            "search",
            query,
            mode,
            "--before",
            "2024-02-01",
            "--tag",
            "sea",
        ])
    };
    let valid = search("ferry")?;
    assert!(valid.stdout.contains("Ferry boarding."), "{valid}");
    for query in ["cancelled", "ferry cancelled", "sea"] {
        let result = search(query)?;
        assert_eq!(result.status.code(), Some(1), "{result}");
    }
    Ok(())
}

/// Checks that competing successors coexist and undated proposals cannot retire a known version.
#[test]
fn current_revisions_depend_on_the_cutoff() -> TestResult {
    let sandbox = wiki(&[
        (
            "original.md",
            "---\nevent_date: '2024-01-01'\nmemory_id: budget-0\n---\nBudget of 100k.\n",
        ),
        (
            "draft.md",
            "---\nsupersedes: budget-0\n---\nBudget under review.\n",
        ),
        (
            "finance.md",
            "---\nevent_date: '2024-03-01'\nupdated: '2024-03-05'\nsupersedes: budget-0\n---\nBudget of 125k.\n",
        ),
        (
            "engineering.md",
            "---\nevent_date: '2024-03-02'\nupdated: '2024-03-06'\nsupersedes: budget-0\n---\nBudget of 140k.\n",
        ),
    ])?;
    let current = document(&sandbox, &["search", "budget", "--current-only"])?;
    let mut hits = paths(&current);
    hits.sort_unstable();
    assert_eq!(hits, ["draft.md", "engineering.md", "finance.md"]);
    let historical = document(
        &sandbox,
        &[
            "search",
            "budget",
            "--current-only",
            "--as-of",
            "2024-02-01",
        ],
    )?;
    assert_eq!(paths(&historical), ["original.md"]);
    let inferred = document(
        &sandbox,
        &[
            "search",
            "What was the budget as of February 1, 2024?",
            "--blend",
            "--current-only",
            "--auto-as-of",
        ],
    )?;
    assert_eq!(paths(&inferred), ["original.md"]);
    let changed = document(
        &sandbox,
        &["search", "budget", "--changed-since", "2024-03-06"],
    )?;
    assert_eq!(paths(&changed), ["engineering.md"]);
    Ok(())
}

/// Checks that an edit and a rebuild break ties between linked pages the same way.
#[test]
fn a_limited_graph_search_keeps_the_same_neighbor_after_an_edit() -> TestResult {
    let sandbox = wiki(&[
        ("s.md", "walrus [[a]] [[b]]\n"),
        ("a.md", "North shore.\n"),
        ("b.md", "South shore.\n"),
    ])?;
    let search = || {
        document(
            &sandbox,
            &["search", "walrus", "--hops", "1", "--limit", "2"],
        )
    };
    let first = search()?;
    assert_eq!(paths(&first), ["s.md", "a.md"]);

    fs::write(sandbox.work().join("a.md"), "Rocky north shore.\n")?;
    let edited = search()?;
    assert_eq!(paths(&edited), paths(&first));
    let rebuild = sandbox.run(&["update", "--rebuild-retrieval"])?;
    assert!(rebuild.status.success(), "{rebuild}");
    assert_eq!(paths(&search()?), paths(&edited));
    Ok(())
}

/// Checks that an existing passage index can add stemming and serve it in a scoped snapshot.
#[test]
fn stemming_and_snapshots_use_a_separate_index() -> TestResult {
    let sandbox = wiki(&[
        ("ops/tools.md", "We are purchasing a brass lathe.\n"),
        ("other.md", "The team purchased a scanner.\n"),
    ])?;
    let plain = document(&sandbox, &["search", "purchased", "--unit", "passage"])?;
    assert_eq!(paths(&plain), ["other.md"]);
    let stemmed = document(&sandbox, &["search", "purchased", "ops", "--stem"])?;
    assert_eq!(paths(&stemmed), ["ops/tools.md"]);

    let first = sandbox.run(&["update", "--rebuild-retrieval", "--snapshot"])?;
    assert!(first.status.success(), "{first}");
    let id = first.stdout.strip_suffix('\n').expect("snapshot ID");
    let again = sandbox.run(&["update", "--snapshot"])?;
    assert!(again.status.success(), "{again}");
    assert_eq!(first.stdout, again.stdout);
    let saved = document(
        &sandbox,
        &["search", "purchased", "ops", "--snapshot", id, "--stem"],
    )?;
    assert_eq!(saved, stemmed);
    for scope in ["./ops", "ops/", ".", "OPS"] {
        let saved = document(&sandbox, &["search", "purchasing", scope, "--snapshot", id])?;
        assert_eq!(paths(&saved), ["ops/tools.md"]);
    }
    for scope in ["../other", "/ops", "ops/tools.md", "missing"] {
        let invalid = sandbox.run(&["search", "purchased", scope, "--snapshot", id])?;
        assert_eq!(invalid.status.code(), Some(2), "{invalid}");
        assert_eq!(invalid.stdout, "");
    }
    assert!(!sandbox.work().join(".wiki/cache/pages.db").try_exists()?);
    Ok(())
}

/// Checks that a comparison keeps both events in time order and resolves dates from each session.
#[test]
fn facets_survive_chronological_ordering() -> TestResult {
    let sandbox = wiki(&[
        (
            "z.md",
            "---\nevent_date: '2023-05-01'\n---\n\
            user: I bought a coffee maker three weeks ago.\n\
            assistant: Enjoy your coffee.\n",
        ),
        (
            "a.md",
            "---\nevent_date: '2023-05-20'\n---\n\
            user: Yesterday my stand mixer suffered a motor malfunction.\n\
            assistant: Sorry to hear about your mixer.\n",
        ),
    ])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "Which happened first, buying the coffee maker or the stand mixer malfunction?",
            "--blend",
            "--facets",
            "--conversation",
            "--order",
            "chronological",
            "--resolve-dates",
            "--limit",
            "2",
        ],
    )?;
    assert_eq!(paths(&result), ["z.md", "a.md"]);
    for (hit, phrase, date) in [
        (&result["results"][0], "three weeks ago", "2023-04-10"),
        (&result["results"][1], "yesterday", "2023-05-19"),
    ] {
        let exchange = &hit["passages"][0];
        assert_eq!(exchange["role"], "mixed", "{hit}");
        assert_eq!(
            exchange["resolved_dates"],
            json!([{"phrase": phrase, "date": date}])
        );
    }
    Ok(())
}

/// Checks that clipping a long turn keeps both the subject and the distant answer.
#[test]
fn focused_passages_keep_separated_evidence() -> TestResult {
    let background = "Unrelated background discussion about routine paperwork. ".repeat(35);
    let page = format!(
        "user: Let us discuss Acme v Northwind Holdings Ltd. {background} \
         The construction of the warehouse facility began in 2014 under the builder contract. {background}\n\
         assistant: Noted the construction start.\n"
    );
    let sandbox = wiki(&[("case.md", &page)])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "In our conversation about Acme v Northwind Holdings Ltd, what year did construction begin?",
            "--blend",
            "--focused",
            "--turn-budget",
            "600",
            "--support-aware",
        ],
    )?;
    let text = result["results"][0]["passages"][0]["text"]
        .as_str()
        .expect("user text");
    assert!(
        text.contains("Northwind") && text.contains("2014"),
        "{text}"
    );
    assert!(text.chars().count() <= 600, "{text}");
    Ok(())
}

/// Checks that an outline reaches later events when only the first turn names the trip.
#[test]
fn outlines_keep_milestones_in_order() -> TestResult {
    let reply = "Check the local wind and tide forecasts. ".repeat(45);
    let stop = "We waited for the crew to finish loading supplies and checking the weather \
                before we set sail from Madeira.";
    let log = format!(
        "user: Our voyage began in Lisbon.\nassistant: {reply}\n\
         user: {stop}\nassistant: {reply}\n\
         user: We spent a week in Tenerife.\nassistant: {reply}\n\
         user: We finally arrived in Dakar.\nassistant: {reply}\n"
    );
    let sandbox = wiki(&[("sailing.md", &log)])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "Summarize our voyage",
            "--blend",
            "--outline",
            "--turn-budget",
            "600",
        ],
    )?;
    let outline = result["results"][0]["passages"]
        .as_array()
        .expect("passages")
        .iter()
        .map(|passage| passage["text"].as_str().expect("text"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut remaining = outline.as_str();
    for place in ["Lisbon", stop, "Tenerife", "Dakar"] {
        let Some((_, rest)) = remaining.split_once(place) else {
            anyhow::bail!("expected {place} next in {outline}");
        };
        remaining = rest;
    }
    Ok(())
}

/// Checks that a date in the query selects the corresponding session without bypassing the tag.
#[test]
fn a_date_in_the_query_preserves_the_tag_filter() -> TestResult {
    let sandbox = wiki(&[
        (
            "books.md",
            "---\nevent_date: '2022-01-15'\ntags: [books]\n---\n\
            user: I finished reading The Glass Harbor today!\nassistant: Wonderful book.\n",
        ),
        (
            "films.md",
            "---\nevent_date: '2024-02-02'\ntags: [films]\n---\n\
            user: I saw The Glass Harbor today!\nassistant: Great movie.\n",
        ),
    ])?;
    let query = "Did I mention The Glass Harbor on February 2, 2024?";
    let hits = document(
        &sandbox,
        &[
            "search",
            query,
            "--blend",
            "--temporal-intent",
            "--order",
            "adaptive",
        ],
    )?;
    assert_eq!(paths(&hits)[0], "films.md");
    let filtered = document(
        &sandbox,
        &[
            "search",
            query,
            "--blend",
            "--temporal-intent",
            "--tag",
            "books",
            "--conversation",
            "--resolve-dates",
        ],
    )?;
    assert_eq!(paths(&filtered), ["books.md"]);
    assert_eq!(
        filtered["results"][0]["passages"][0]["resolved_dates"],
        json!([{"phrase": "today", "date": "2022-01-15"}])
    );
    Ok(())
}

/// Checks that invalid combinations and bounds report usage errors without emitting results.
#[test]
fn invalid_retrieval_options_leave_stdout_empty() -> TestResult {
    let sandbox = wiki(&[("a.md", "walrus\n")])?;
    for (args, reason) in [
        (&["search", "walrus", "--raw", "--relaxed"][..], "--relaxed"),
        (&["search", "walrus", "--raw", "--any"], "--any"),
        (&["search", "walrus", "--relaxed", "--any"], "--any"),
        (
            &["search", "walrus", "--unit", "page", "--stem"],
            "--unit page",
        ),
        (
            &["search", "walrus", "--section", "--unit", "passage"],
            "--section",
        ),
        (
            &["search", "walrus", "--snippet-tokens", "65"],
            "--snippet-tokens",
        ),
        (&["search", "walrus", "--min-score", "NaN"], "--min-score"),
        (&["search", "walrus", "--hops", "3"], "--hops"),
        (&["search", "walrus", "--turn-budget", "0"], "--turn-budget"),
        (
            &["search", "walrus", "--context-budget", "0"],
            "--context-budget",
        ),
        (
            &["search", "walrus", "--reference-date", "not-a-date"],
            "not-a-date",
        ),
        (&["search", "walrus", "--snapshot", "../bad"], "snapshot"),
        (
            &["search", "walrus", "--snapshot", &"a".repeat(64)],
            "snapshot not found",
        ),
        (&["search", "(((", "--raw", "--unit", "passage"], "FTS5"),
        (&["map", "--topics", "--entities"], "--entities"),
        (&["map", "--topics", "--entity", "walrus"], "--entity"),
        (&["map", "--entities", "--limit", "0"], "--limit"),
        (
            &["update", "--check", "--rebuild-retrieval"],
            "--rebuild-retrieval",
        ),
        (&["update", "--check", "--snapshot"], "--snapshot"),
    ] {
        let output = sandbox.run(args)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert_eq!(output.stdout, "", "{args:?}");
        assert!(
            output.stderr.starts_with("error: ") && output.stderr.contains(reason),
            "{args:?}: {output}"
        );
    }
    Ok(())
}

/// Checks that a long run of similar matches cannot crowd the answer out of a short excerpt.
#[test]
fn focused_search_keeps_the_answer_after_repeated_delays() -> TestResult {
    let mut log = "## Delayed\nuser: The ferry trial was postponed.\n".repeat(34);
    log.push_str("## Opening\nuser: Ferry service began in 2019.\n");
    let sandbox = wiki(&[
        ("log.md", &log),
        ("ticket.md", "I bought a ferry ticket.\n"),
        ("crew.md", "Ferry crew shifts.\n"),
    ])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "What year did ferry service start?",
            "--any",
            "--focused",
            "--candidates",
            "80",
            "--turn-budget",
            "130",
        ],
    )?;
    assert_eq!(paths(&result)[0], "log.md");
    let passages = result["results"][0]["passages"]
        .as_array()
        .expect("passages");
    let answer = passages.last().expect("opening");
    assert_eq!(answer["text"], "user: Ferry service began in 2019.");
    Ok(())
}

/// Checks that a multi-megabyte outline reaches later stops without crossing the cutoff.
#[test_case("--conversation")]
#[test_case("--focused")]
fn large_outlines_sample_only_eligible_sessions(mode: &str) -> TestResult {
    let mut log = "## [2024-01-15]\nuser: The voyage began in Lisbon.\n".to_owned();
    let reply = "The weather was mild. ".repeat(48 * 1024);
    for (month, port) in [(2, "Madeira"), (3, "Tenerife"), (4, "Dakar")] {
        let entry =
            format!("## [2024-{month:02}-01]\nuser: We explored {port}.\nassistant: {reply}\n");
        log.push_str(&entry);
    }
    let sandbox = wiki(&[("log.md", &log)])?;
    let result = document(
        &sandbox,
        &[
            "search",
            "Summarize our voyage.",
            mode,
            "--any",
            "--outline",
            "--turn-budget",
            "800",
            "--before",
            "2024-04-01",
        ],
    )?;
    let passages = result["results"][0]["passages"]
        .as_array()
        .expect("passages");
    let dates: Vec<_> = passages
        .iter()
        .map(|p| p["event_date"].as_str().expect("date"))
        .collect();
    assert!(
        dates.contains(&"2024-02-01") && dates.contains(&"2024-03-01"),
        "{dates:?}"
    );
    assert!(!dates.contains(&"2024-04-01"), "{dates:?}");
    Ok(())
}
