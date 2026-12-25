//! Speaker attribution and the context kept around a search hit.

use std::fs;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::retrieval::wiki;

/// Searches a single page and returns its passages in display order.
fn passages(source: &str, args: &[&str]) -> TestResult<Value> {
    let sandbox = wiki(&[("log.md", source)])?;
    let args = [&["search"][..], args].concat();
    let mut document = document(&sandbox, &args)?;
    Ok(document["results"][0]["passages"].take())
}

/// Checks that a repeated name identifies a transcript while prose labels do not.
#[test]
fn repeated_speakers_are_distinct_from_field_labels() -> TestResult {
    let args = ["ferry", "--conversation"];
    let chat = "Session timestamp: 2024-03-11 16:40\n## Crew\n\
        Alice Baker: Our ferry leaves at noon.\n\nBob: I'll get the tickets.\n\n\
        Alice Baker: See you at the dock.\n";
    let turns = passages(chat, &args)?;
    assert_eq!(turns[0]["role"], "user");
    assert_eq!(turns[0]["line_start"], 3);
    assert_eq!(turns[0]["line_end"], 7);
    assert_eq!(
        turns[0]["text"],
        "Alice Baker: Our ferry leaves at noon.\nBob: I'll get the tickets.\n\
         Alice Baker: See you at the dock."
    );

    let notes = "## Plans\nNote: We need ferry tickets.\nNote: See the website.\n\
        https://ferry.example\nWhen the tickets were last checked: yesterday\nteam: operations";
    let prose = passages(notes, &args)?;
    assert!(prose[0].get("role").is_none());
    assert_eq!(prose[0]["text"], notes);
    Ok(())
}

/// Checks that a named participant cannot absorb an explicit assistant reply.
#[test_case("Alice: Which pier?\nassistant: Pier 12.\nAlice: Thanks."; "one reply")]
#[test_case("Alice: Ready?\nassistant: Yes.\nAlice: Which pier?\nassistant: Pier 12."; "two replies")]
fn a_named_speaker_keeps_the_assistants_role(log: &str) -> TestResult {
    let hits = passages(log, &["pier", "--focused"])?;
    let text = hits[0]["text"].as_str().expect("exchange");
    assert!(
        text.contains("Alice: Which pier?\nassistant: Pier 12."),
        "{text}"
    );
    assert_eq!(hits[0]["role"], "mixed");
    Ok(())
}

/// Checks that only the newline between speakers counts against the budget.
#[test_case(""; "no final newline")]
#[test_case("\n"; "final newline")]
fn an_exact_fit_keeps_the_reply(ending: &str) -> TestResult {
    let exchange = "user: How much is the ferry?\nassistant: It costs $85 per person.";
    let page = format!("{exchange}{ending}");
    let budget = exchange.len().to_string();
    for options in [
        &["ferry", "--conversation"][..],
        &["ferry", "--turn-budget", &budget],
        &["costs", "--focused", "--turn-budget", &budget],
    ] {
        let hits = passages(&page, options)?;
        assert_eq!(hits[0]["text"], exchange);
        assert_eq!(hits[0]["role"], "mixed");
    }
    Ok(())
}

/// Checks that a question made up of common words still gets a reply.
#[test]
fn a_focused_question_keeps_its_answer_without_content_words() -> TestResult {
    let exchange = "user: Who are you?\nassistant: I am the librarian.";
    let hits = passages(exchange, &["who are you", "--focused"])?;
    assert_eq!(hits[0]["text"], exchange);
    Ok(())
}

/// Checks that a small budget keeps the answer at the start of a long reply.
#[test]
fn a_short_excerpt_can_include_part_of_the_reply() -> TestResult {
    let answer = "user: Ferry?\nassistant: Board at Pier 12.";
    let log = format!("{answer} {}", "Bring ID. ".repeat(20));
    let hits = passages(&log, &["ferry", "--focused", "--turn-budget", "150"])?;
    let text = hits[0]["text"].as_str().expect("exchange");
    assert!(text.starts_with(answer), "{text}");
    assert!(text.chars().count() <= 150);
    assert_eq!(hits[0]["role"], "mixed");

    let tiny = passages(&log, &["ferry", "--focused", "--turn-budget", "25"])?;
    assert_eq!(tiny[0]["text"], "user: Ferry?");
    Ok(())
}

/// Checks that space reserved for context cannot cut a matching identifier.
#[test]
fn a_long_question_keeps_the_whole_identifier() -> TestResult {
    let identifier = "Abcdefg".repeat(40);
    let log = format!(
        "user: {} {identifier}?\nassistant: Yes.",
        "Notes. ".repeat(30)
    );
    let hits = passages(&log, &[&identifier, "--focused", "--turn-budget", "300"])?;
    let text = hits[0]["text"].as_str().expect("exchange");
    assert!(text.contains(&identifier), "{text}");
    assert!(text.contains("assistant: Yes."), "{text}");
    assert!(text.chars().count() <= 300);
    Ok(())
}

/// Checks that a separate topic does not cut a date out of an exchange that fits.
#[test_case("submitted"; "matched question")]
#[test_case("thesis"; "matched reply")]
fn unrelated_dialogue_leaves_room_for_a_complete_exchange(query: &str) -> TestResult {
    let exchange = format!(
        "user: I submitted it today.\nassistant: Your defense is June 9. {}Your thesis was approved.",
        "Read the instructions. ".repeat(64)
    );
    let log = format!(
        "{exchange}\n## Transport\nuser: Is the train on time?\nassistant: {}",
        "Ticket sales are open. ".repeat(140)
    );
    let hits = passages(&log, &[query, "--focused"])?;
    assert_eq!(hits[0]["text"], exchange);
    Ok(())
}

/// Checks that a shared question prefix does not displace the first answer.
#[test]
fn a_shared_question_prefix_leaves_room_for_the_answer() -> TestResult {
    let exchange = format!(
        "user: Tell me about the ferry.\nassistant: {}Board at Pier 12.",
        "Identification required. ".repeat(53)
    );
    let log = format!(
        "{exchange}\nuser: Tell me about the trains.\nassistant: {}",
        "See the timetable. ".repeat(180)
    );
    let hits = passages(&log, &["Tell me about the ferry", "--any", "--focused"])?;
    assert!(hits[0]["text"].as_str().expect("text").contains(&exchange));
    Ok(())
}

/// Checks that competing exchanges leave room for the end of the best reply.
#[test_case("silver telescope"; "matched question")]
#[test_case("parcel ready receipt"; "matched reply")]
fn spare_room_keeps_the_conclusion_of_the_best_reply(query: &str) -> TestResult {
    let exchange = format!(
        "user: Is the silver telescope here?\nassistant: Your parcel is ready. {}\
         Collect it at counter 17.",
        "Keep your receipt. ".repeat(32)
    );
    let log = format!(
        "{exchange}\nuser: What about the other telescope parcel?\n\
         assistant: {}",
        "The courier will call. ".repeat(80)
    );
    let hits = passages(
        &log,
        &[query, "--any", "--focused", "--turn-budget", "1500"],
    )?;
    let text = hits[0]["text"].as_str().expect("exchange");
    assert!(text.contains(&exchange), "{text}");
    assert!(text.contains("other telescope parcel"), "{text}");
    Ok(())
}

/// A matching policy has priority over a follow-up that only supplies context.
#[test]
fn an_answer_to_a_clarification_cannot_clip_a_policy() -> TestResult {
    let exchange = "user: Is the ferry running?\nassistant: Which day?";
    let policy = "## Terms\nFerry service is available on weekdays during the summer. It ends this Thursday.";
    let log = format!("{exchange}\nuser: Friday with a bicycle.\n{policy}");
    let budget = (exchange.len() + 1 + policy.len()).to_string();
    let hits = passages(&log, &["ferry", "--focused", "--turn-budget", &budget])?;
    assert_eq!(hits[1]["text"], policy);
    Ok(())
}

/// Checks that a short answer to a clarification stays in its own exchange.
#[test_case("Which day works?", "", 0, true; "clarification")]
#[test_case("Which day works?", "", 1, false; "one character short")]
#[test_case("Which day works?", "## Other plans\n", 0, false; "new topic")]
#[test_case("I will check.", "", 0, false; "no clarification")]
fn a_clarification_keeps_the_users_answer(
    reply: &str,
    heading: &str,
    shortfall: usize,
    keep: bool,
) -> TestResult {
    let exchange = format!("user: Could we move my piano lesson?\nassistant: {reply}");
    let answer = "user: Friday after the matinée.";
    let log = format!("{exchange}\n{heading}{answer}\nassistant: Great.\nuser: How is traffic?");
    let budget = (exchange.chars().count() + 1 + answer.chars().count() - shortfall).to_string();
    let hits = passages(&log, &["piano", "--focused", "--turn-budget", &budget])?;
    let expected = if keep {
        format!("{exchange}\n{answer}")
    } else {
        exchange
    };
    assert_eq!(hits.as_array().expect("passages").len(), 1);
    assert_eq!(hits[0]["text"], expected);
    Ok(())
}

/// Checks that rank weighting leaves room for every reply when the
/// shared budget covers the text, even just below the sum of the caps.
#[test_case(48_000; "full allowance")]
#[test_case(47_999; "one character short")]
fn a_generous_context_budget_keeps_long_replies(budget: usize) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let exchange = format!("user: Ferry report?\nassistant: {}", "clear ".repeat(640));
    for page in 1..=12 {
        fs::write(sandbox.work().join(format!("log{page}.md")), &exchange)?;
    }
    let result = document(
        &sandbox,
        &[
            "search",
            "ferry",
            "--limit",
            "12",
            "--turn-budget",
            "4000",
            "--context-budget",
            &budget.to_string(),
        ],
    )?;
    let hits = result["results"].as_array().expect("results");
    assert_eq!(hits.len(), 12);
    for hit in hits {
        assert_eq!(hit["passages"][0]["text"], exchange);
    }
    Ok(())
}

/// A long reply should leave room for the event that prompted it.
#[test]
fn a_focused_reply_keeps_the_original_event() -> TestResult {
    let event = "user: I submitted it today.";
    let chat = format!(
        "{event}\nAI:\n{} Congratulations on your thesis defense!",
        "Remember to keep in touch. ".repeat(30)
    );
    let budget = (chat.len() - 1).to_string();
    let turns = passages(
        &chat,
        &["thesis defense", "--focused", "--turn-budget", &budget],
    )?;
    let text = turns[0]["text"].as_str().expect("exchange");
    assert!(text.starts_with(&format!("{event}\nAI:\n")), "{text}");
    assert!(text.contains("thesis defense"), "{text}");

    let complete = passages(&chat, &["thesis defense", "--focused"])?;
    assert_eq!(complete[0]["text"], chat);
    Ok(())
}

/// Only the question or the follow-up can fit alongside this reply.
#[test]
fn the_question_precedes_an_unrelated_follow_up() -> TestResult {
    let chat = format!(
        "user: I submitted it today.\nassistant: {} Your thesis was approved.\n\
         user: Is the train on time?",
        "x".repeat(600)
    );
    let turns = passages(&chat, &["thesis", "--focused", "--turn-budget", "520"])?;
    let text = turns[0]["text"].as_str().expect("exchange");
    assert!(text.contains("submitted it today"), "{text}");
    assert!(text.contains("thesis"), "{text}");
    assert!(!text.contains("train"), "{text}");
    Ok(())
}

/// More room for a reply should not cut off an answer that already fit.
#[test]
fn a_larger_budget_keeps_the_answer() -> TestResult {
    let chat = format!(
        "user: Ferry timetable? {}\nassistant: {} Boarding starts at noon. {}",
        "x".repeat(2730),
        "y".repeat(750),
        "z".repeat(800)
    );
    for budget in ["3900", "4000"] {
        let turns = passages(&chat, &["ferry", "--focused", "--turn-budget", budget])?;
        let text = turns[0]["text"].as_str().expect("exchange");
        assert!(text.contains("Boarding starts at noon"), "{text}");
    }
    Ok(())
}

/// Checks that a long answer keeps its speaker and the match near the end
/// of a single sentence. Even a tiny excerpt must end at a character boundary.
#[test_case("Remind me which Torx screwdriver you recommended", 150, "Torx screwdriver"; "matched tool")]
#[test_case("recommended", 5, "recom"; "prefix of a long word")]
#[test_case("工具箱", 2, "工具"; "prefix of a multibyte match")]
fn recalling_a_recommendation_clips_the_assistant_reply(
    query: &str,
    cap: usize,
    expected: &str,
) -> TestResult {
    let chat = format!(
        "system: Keep replies brief.\nHuman: Which tool did you choose?\nAI:\n\
         {} I recommended the Torx screwdriver in 2023. 工具箱\n",
        "雪".repeat(700)
    );
    let turns = passages(
        &chat,
        &[
            query,
            "--blend",
            "--focused",
            "--turn-budget",
            &cap.to_string(),
        ],
    )?;
    assert_eq!(turns[0]["role"], "assistant");
    let text = turns[0]["text"].as_str().expect("reply");
    assert!(text.contains(expected), "{text}");
    assert!(text.chars().count() <= cap, "{text}");
    Ok(())
}

/// Checks that overlapping snippets merge within a section but never pull
/// in the next heading or surrounding blank lines.
#[test]
fn nearby_hits_share_one_excerpt() -> TestResult {
    let timetable = "Ferry departures\n    # Updated weekly\nFerry arrivals\nCheck the gate";
    let page = format!("\n{timetable}\n\n## Holiday hours\nFerry canceled\n");
    let hits = passages(
        &page,
        &["ferry", "--passages", "1", "--snippet-tokens", "8"],
    )?;
    assert_eq!(hits[0]["text"], timetable);
    assert_eq!(hits[0]["line_start"], 2);
    assert_eq!(hits[0]["line_end"], 5);
    Ok(())
}

/// Checks that a date in a neighboring section uses its own heading.
#[test]
fn a_neighbor_keeps_its_own_reference_date() -> TestResult {
    let page = "## 2024-03-10\nI booked yesterday.\n## 2024-03-11\nThe ferry departed.\n";
    let hits = passages(page, &["ferry", "--neighbors", "1", "--resolve-dates"])?;
    assert_eq!(hits[0]["event_date"], "2024-03-11");
    assert_eq!(
        hits[0]["resolved_dates"],
        json!([{"phrase": "yesterday", "date": "2024-03-09"}])
    );
    Ok(())
}

/// Checks that cutting through a number cannot change the date, even
/// when another complete phrase remains in the same excerpt.
#[test_case("--turn-budget", "38", "\nassistant: OK."; "dialogue")]
#[test_case("--context-budget", "32", ""; "indexed prose")]
fn clipped_dates_must_be_complete(option: &str, budget: &str, reply: &str) -> TestResult {
    let log = format!("## 2024-03-10\nuser: We left port 12 days ago by ferry. Today{reply}");
    let hits = passages(&log, &["ferry", option, budget, "--resolve-dates"])?;
    let text = hits[0]["text"].as_str().expect("excerpt");
    assert!(text.contains("...2 days ago by ferry. Today"), "{text}");
    assert_eq!(
        hits[0]["resolved_dates"],
        json!([{"phrase": "today", "date": "2024-03-10"}])
    );

    let full = passages(&log, &["ferry", "--conversation", "--resolve-dates"])?;
    assert_eq!(
        full[0]["resolved_dates"][0],
        json!({"phrase": "12 days ago", "date": "2024-02-27"})
    );
    Ok(())
}

/// Checks that a word cut at the end of a passage cannot become a date.
#[test]
fn a_partial_word_is_not_a_date() -> TestResult {
    let prefix = "## 2024-03-10\nFerry service starts today";
    let log = format!("{prefix}ish.");
    let hits = passages(
        &log,
        &[
            "ferry",
            "--turn-budget",
            &prefix.len().to_string(),
            "--resolve-dates",
        ],
    )?;
    assert_eq!(hits[0]["text"], prefix);
    assert!(hits[0].get("resolved_dates").is_none());
    Ok(())
}

/// Checks that derived dates yield to the source text under a byte limit.
#[test_case(true; "full exchange")]
#[test_case(false; "clipped excerpt")]
fn the_source_exchange_takes_priority_over_derived_dates(whole: bool) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let exchange = "user: I bought ferry tickets yesterday.\nassistant: Thanks!";
    fs::write(
        sandbox.work().join("log.md"),
        format!("## [2024-03-11] Booking\n{exchange}\n"),
    )?;
    let args = ["search", "ferry", "--conversation", "--json"];
    let plain = sandbox.run(&args)?;
    assert!(plain.status.success(), "{plain}");
    let mut budget = plain.stdout.len();
    if !whole {
        budget -= exchange.len() - "ferry".len();
    }
    let mut command = sandbox.command(&args);
    command.args(["--resolve-dates", "--max-bytes", &budget.to_string()]);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    assert!(output.stdout.len() <= budget);
    let document: Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(document["summary"]["truncated"], true);
    let hit = &document["results"][0]["passages"][0];
    assert!(hit.get("resolved_dates").is_none());
    if whole {
        assert_eq!(hit["text"], exchange);
    } else {
        let excerpt = hit["text"].as_str().expect("excerpt");
        assert!(
            excerpt.contains("ferry") && !excerpt.contains("yesterday"),
            "{excerpt}"
        );
    }
    Ok(())
}

/// Checks that the excluded term in a raw expression cannot select a turn.
#[test_case("--conversation")]
#[test_case("--focused")]
fn raw_expressions_keep_the_matching_chunk(mode: &str) -> TestResult {
    let active = "## Active\nuser: The ferry is running.\nassistant: OK.";
    let log = format!(
        "{active}\n## Archived\nuser: The ferry is not running, cancelled.\nassistant: Fine.\n"
    );
    let hits = passages(&log, &["ferry NOT cancelled", "--raw", mode])?;
    assert_eq!(hits.as_array().expect("passages").len(), 1);
    assert_eq!(hits[0]["text"], active);
    assert!(hits[0].get("role").is_none());
    Ok(())
}

/// An extra stemmed hit on the heading cannot displace the matching turn.
#[test]
fn a_stemmed_heading_keeps_the_exact_reply() -> TestResult {
    let log = format!(
        "## Deployed\nuser: {}Deploy today.\nassistant: Done.",
        "Background. ".repeat(40)
    );
    let hits = passages(
        &log,
        &["deploy", "--stem", "--focused", "--turn-budget", "30"],
    )?;
    let excerpt = hits[0]["text"].as_str().expect("excerpt");
    assert!(excerpt.contains("Deploy today."), "{hits}");
    assert_eq!(hits[0]["line_start"], 2);
    Ok(())
}

/// Checks that a match in the introduction stays visible when the same
/// chunk contains a conversation about something else.
#[test_case("ferry")]
#[test_case("ferry lunch")]
fn an_introduction_cannot_be_replaced_by_dialogue(query: &str) -> TestResult {
    let log = "The ferry costs $4.\nuser: What time is lunch?\nassistant: Noon.";
    let hits = passages(log, &[query, "--conversation"])?;
    assert_eq!(hits[0]["text"], log);
    assert!(hits[0].get("role").is_none());
    Ok(())
}

/// Checks that an undated subheading inherits its session date and
/// apparent headings or speakers inside a code block stay in the turn.
#[test]
fn a_turn_ends_at_the_next_session() -> TestResult {
    let source = "## [2024-03-10] Visit\r\n### Notes\r\n\
        user: The ferry booking is saved here.\r\n\
        ~~~\r\n## [2025-06-07]\r\nassistant: example\r\n~~~\r\n\
        ## [2024-03-12] Return\r\nuser: The ferry was late.\r\n";
    let hits = passages(
        source,
        &[
            "ferry",
            "--conversation",
            "--before",
            "2024-03-12",
            "--with-heading",
            "--show-meta",
        ],
    )?;
    let hits = hits.as_array().expect("passages");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["role"], "user");
    assert_eq!(hits[0]["heading"], "### Notes");
    assert_eq!(hits[0]["event_date"], "2024-03-10");
    assert_eq!(hits[0]["line_end"], 7);
    assert_eq!(
        hits[0]["text"],
        "user: The ferry booking is saved here.\n~~~\n## [2025-06-07]\nassistant: example\n~~~"
    );
    Ok(())
}

/// Checks that a limit keeps whole exchanges and gives priority
/// to the strongest match at the end of a transcript.
#[test]
fn a_passage_limit_prioritizes_the_best_exchange() -> TestResult {
    let booking = "user: Where is the ferry ticket?\nassistant: In your inbox.";
    let departure = "user: Is the ferry schedule on the ticket?\nassistant: Yes.";
    let source =
        format!("# Plan\nuser: Take the ferry.\n# Booking\n{booking}\n# Departure\n{departure}\n");
    for (count, expected) in [("1", &[departure][..]), ("2", &[booking, departure][..])] {
        let hits = passages(
            &source,
            &[
                "ferry schedule ticket",
                "--any",
                "--conversation",
                "--passages",
                count,
            ],
        )?;
        let hits = hits.as_array().expect("passages");
        let text: Vec<_> = hits
            .iter()
            .map(|hit| hit["text"].as_str().expect("exchange"))
            .collect();
        assert_eq!(text, expected);
        assert!(hits.iter().all(|hit| hit["role"] == "mixed"));
    }
    Ok(())
}

/// Checks that a policy under its own heading stays separate from the
/// related exchange and never picks up a later revision.
#[test]
fn focused_search_keeps_the_match_and_the_related_exchange() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let exchange = "user: I paid $20 for the ferry.\nassistant: Here are the terms.";
    let policy = "### Terms\nThe ferry refund takes three days.";
    let log = format!(
        "## 2024-03-11\n{exchange}\n{policy}\n\
         ## 2024-03-12\nuser: My ferry refund took a week.\n"
    );
    fs::write(sandbox.work().join("log.md"), log)?;
    let saved = sandbox.run(&["update", "--snapshot"])?;
    let id = saved.stdout.strip_suffix('\n').expect("snapshot ID");
    let args = [
        "search",
        "ferry refund",
        "--focused",
        "--before",
        "2024-03-12",
        "--order",
        "chronological",
    ];
    let result = document(&sandbox, &args)?;
    let hits = result["results"][0]["passages"]
        .as_array()
        .expect("passages");
    assert_eq!(hits.len(), 2, "{hits:?}");
    assert_eq!(hits[0]["text"], exchange);
    assert_eq!(hits[0]["role"], "mixed");
    assert_eq!(hits[1]["text"], policy);
    assert!(hits[1].get("role").is_none());

    // The policy alone matches both terms in the index.
    for options in [&["--passages", "1"][..], &["--raw"], &["--snapshot", id]] {
        let result = document(&sandbox, &[&args[..], options].concat())?;
        assert_eq!(
            result["results"][0]["passages"],
            json!([hits[1]]),
            "{options:?}"
        );
    }
    Ok(())
}

/// A quoted speaker and a separate policy can both answer the question.
#[test]
fn a_matching_exchange_keeps_the_policy_in_another_section() -> TestResult {
    let page = "---\ndesc: Island ferry\n---\n## Questions\n\
        user: Island ferry tickets were expensive. Can I get my money back?\n\
        assistant: Let me check.\n## Terms\nFerry refunds close Friday.";
    let hits = passages(page, &["ferry", "--focused", "--passages", "3"])?;
    let hits = hits.as_array().expect("passages");
    assert_eq!(hits.len(), 2, "{hits:?}");
    assert_eq!(hits[0]["role"], "mixed");
    assert!(
        hits[0]["text"]
            .as_str()
            .expect("text")
            .contains("Island ferry")
    );
    assert_eq!(hits[1]["text"], "## Terms\nFerry refunds close Friday.");
    assert!(hits[1].get("role").is_none());
    Ok(())
}

/// Checks that the indexed copy of a second exchange costs no extra space.
#[test_case(&[]; "matching chunks")]
#[test_case(&["--neighbors", "1"]; "with context")]
fn repeated_exchanges_leave_room_for_a_policy(options: &[&str]) -> TestResult {
    let exchange = "user: Ferry?\nassistant: Ferry.";
    let policy = "## Tickets\nThe ferry costs $20.";
    let log = format!("{exchange}\n## More\n{exchange}\n{policy}");
    let args = ["ferry", "--focused", "--passages", "3"];
    let hits = passages(&log, &[&args[..], options].concat())?;
    assert_eq!(hits[0]["text"], exchange);
    assert_eq!(hits[1]["text"], exchange);
    assert_eq!(hits[2]["text"], policy, "{hits}");
    Ok(())
}

/// A following speaker should not cost a policy its preceding context.
#[test_case(""; "last section")]
#[test_case("\n\nuser: Lunch?\nassistant: Noon."; "another speaker follows")]
fn a_policy_keeps_its_previous_neighbor(follow_up: &str) -> TestResult {
    let exchange = "user: Ferry?\nassistant: Ferry.";
    let policy = "## Terms\nBicycles included.\n## Tickets\nThe ferry costs $20.";
    let log = format!("{exchange}\n{policy}{follow_up}");
    let hits = passages(
        &log,
        &["ferry", "--focused", "--passages", "3", "--neighbors", "1"],
    )?;
    assert_eq!(hits[1]["text"], policy, "{hits}");
    Ok(())
}

/// Checks that a further match uses the space left after the exchange.
#[test_case("", "", false; "one policy")]
#[test_case("## Hours\nFerry until noon.\n", "", false; "two policies")]
#[test_case("", "\nuser: Lunch?\nassistant: Noon.", false; "another speaker follows")]
#[test_case("", "\nuser: Lunch?\nassistant: Noon.", true; "the price is near the end")]
fn a_long_policy_keeps_the_matched_price(hours: &str, follow_up: &str, late: bool) -> TestResult {
    let exchange = "user: Ferry?\nassistant: Ferry.";
    let notes = "Bring ID. ".repeat(10);
    let policy = if late {
        format!("{notes}The ferry costs $20.")
    } else {
        format!("The ferry costs $20. {notes}")
    };
    let log = format!("{exchange}\n{hours}## Tickets\n{policy}{follow_up}");
    let budget = 80 + hours.len();
    let hits = passages(
        &log,
        &[
            "ferry",
            "--focused",
            "--turn-budget",
            &budget.to_string(),
            "--passages",
            "3",
        ],
    )?;
    assert_eq!(hits[0]["text"], exchange);
    let hit = hits.as_array().expect("passages").last().expect("policy");
    let text = hit["text"].as_str().expect("text");
    assert!(text.contains("The ferry costs $20."), "{text}");
    assert!(exchange.len() + 1 + hours.len() + text.chars().count() <= budget);
    assert!(hit.get("role").is_none());
    Ok(())
}

/// Checks that a speaker after the matching policy stays outside its citation.
#[test]
fn a_later_exchange_leaves_the_policy_intact() -> TestResult {
    let exchange = "user: Ferry?\r\nassistant: Ferry.";
    let policy = "## 2025-03-11 Tickets\r\nThe ferry cost €20 yesterday.";
    let log = format!("{exchange}\r\n{policy}\r\nuser: Lunch today?\r\nassistant: Noon.");
    let hits = passages(
        &log,
        &["ferry", "--focused", "--passages", "2", "--resolve-dates"],
    )?;
    assert_eq!(hits[0]["text"], exchange.replace("\r\n", "\n"));
    let hit = &hits[1];
    assert_eq!(hit["text"], policy.replace("\r\n", "\n"));
    assert!(hit.get("role").is_none());
    assert_eq!(hit["line_start"], 3);
    assert_eq!(hit["line_end"], 4);
    assert_eq!(hit["byte_start"], exchange.len() + 2);
    assert_eq!(hit["byte_end"], exchange.len() + 2 + policy.len());
    assert_eq!(
        hit["resolved_dates"],
        json!([{"phrase": "yesterday", "date": "2025-03-10"}])
    );
    Ok(())
}

/// Speaker labels in a comment do not turn notes into dialogue.
#[test]
fn comments_do_not_supply_related_turns() -> TestResult {
    let page = "## Notes\n<!--\nuser: I paid $50 for the ferry.\nassistant: Noted.\n-->\n\
        ## Terms\nFerry refunds close Friday.";
    let hits = passages(page, &["ferry refunds", "--focused"])?;
    assert_eq!(hits.as_array().expect("passages").len(), 1, "{hits}");
    assert_eq!(hits[0]["text"], "## Terms\nFerry refunds close Friday.");
    Ok(())
}

/// Checks that an outline preserves the full trip when it fits.
#[test_case("--conversation")]
#[test_case("--focused")]
fn an_outline_keeps_short_conversations_whole(mode: &str) -> TestResult {
    let log = format!(
        "user: Our voyage began in Lisbon.\nassistant: Noted.\n\
         user: {}Our voyage ended in Madeira.\nassistant: Great.",
        "We sailed west. ".repeat(44)
    );
    let hits = passages(&log, &["Summarize our voyage", "--any", "--outline", mode])?;
    assert_eq!(hits[0]["text"], log);
    Ok(())
}

/// Dialogue can supplement the indexed sections without replacing either.
#[test_case("user: My ferry ticket cost $20.", true)]
#[test_case("user: What time is lunch?", false)]
fn an_outline_keeps_both_policies(question: &str, related: bool) -> TestResult {
    let page = format!(
        "## Refunds\nFerry refunds take three days.\n\
         ## Deadline\nFerry refunds close Friday.\n\
         ## Questions\n{question}\nassistant: Let me check."
    );
    let hits = passages(
        &page,
        &[
            "Summarize ferry refunds",
            "--blend",
            "--focused",
            "--outline",
        ],
    )?;
    let text = hits
        .as_array()
        .expect("passages")
        .iter()
        .map(|p| p["text"].as_str().expect("text"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("three days") && text.contains("Friday"),
        "{text}"
    );
    assert_eq!(text.contains(question), related, "{text}");
    Ok(())
}

/// Checks that byte selection keeps the qualifying exchange ahead of
/// earlier context, even when the output is requested in date order.
#[test]
fn a_byte_budget_favors_the_complete_match() -> TestResult {
    let approval = "user: Ticket refund for the ferry?\nassistant: Approved.";
    let log = format!(
        "## 2025-01-01\nuser: About the ferry.\nassistant: Maybe.\n## 2025-05-01\n{approval}\n"
    );
    let hits = passages(
        &log,
        &[
            "ferry ticket refund",
            "--conversation",
            "--order",
            "chronological",
            "--max-bytes",
            "550",
        ],
    )?;
    assert_eq!(hits[0]["text"], approval);
    assert_eq!(hits[0]["line_start"], 5);
    Ok(())
}

/// Checks that sentence clipping preserves punctuation and spacing.
#[test_case("--conversation")]
#[test_case("--focused")]
fn a_price_and_a_url_survive_sentence_clipping(mode: &str) -> TestResult {
    let quote = "The ferry costs $12.50.  Book on boats.example.com.";
    let log = format!(
        "user: How much?\nassistant: {quote} {}\n",
        "Details from the ticket counter. ".repeat(140)
    );
    let hits = passages(&log, &["ferry", mode])?;
    let text = hits[0]["text"].as_str().expect("excerpt");
    assert!(text.contains(quote), "{text}");
    assert!(text.ends_with("..."), "{text}");
    Ok(())
}

/// Checks that dated exchanges within a single page run earliest first.
#[test_case(&["ferry bus", "--any", "--conversation", "--order", "chronological"])]
#[test_case(&["Summarize ferry bus", "--any", "--outline"])]
fn dated_turns_follow_the_timeline(args: &[&str]) -> TestResult {
    let log = "## 2025-03-01\nuser: Tell me about it.\nassistant: The ferry costs $12.50.\n\
               ## 2025-01-01\nuser: Tell me about the bus.\nassistant: It costs $18.\n";
    let hits = passages(log, args)?;
    assert_eq!(hits[0]["event_date"], "2025-01-01");
    assert_eq!(hits[1]["event_date"], "2025-03-01");
    let bounded = [args, &["--max-bytes", "4096"]].concat();
    assert_eq!(passages(log, &bounded)?, hits);
    Ok(())
}

/// Checks that the sole match near the end of a long line survives
/// character and serialized byte limits.
#[test_case(&["--conversation"])]
#[test_case(&["--passages", "1", "--max-bytes", "480"])]
#[test_case(&["--unit", "passage", "--max-bytes", "480"])]
#[test_case(&["--focused", "--turn-budget", "75", "--max-bytes", "480"])]
fn a_clipped_passage_stays_centered_on_the_match(options: &[&str]) -> TestResult {
    let line = format!(
        "{}The café is open.",
        "These are earlier notes. ".repeat(200)
    );
    let mut args = vec!["cafe"];
    args.extend(options);
    let hits = passages(&line, &args)?;
    let text = hits[0]["text"].as_str().expect("excerpt");
    assert!(text.contains("café"), "{text}");
    Ok(())
}

/// An exact heading match can also have an inflected body match in a
/// later chunk. Clip around the word the reader will see.
#[test]
fn a_heading_match_does_not_hide_the_stemmed_body_match() -> TestResult {
    let page = format!(
        "## Deploy\n{}\nuser: {}project deployed.\nassistant: Done!\n",
        "notes ".repeat(200),
        "more ".repeat(48),
    );
    let hits = passages(
        &page,
        &[
            "deploy NOT notes",
            "--raw",
            "--stem",
            "--focused",
            "--turn-budget",
            "90",
        ],
    )?;
    let text = hits[0]["text"].as_str().expect("excerpt");
    assert!(text.contains("deployed"), "{text}");
    Ok(())
}

/// A single identifier can be wider than the available text budget.
#[test]
fn a_long_identifier_keeps_a_citable_prefix() -> TestResult {
    let identifier = "Abcdefg".repeat(100);
    let hits = passages(&identifier, &[&identifier, "--max-bytes", "512"])?;
    let text = hits[0]["text"].as_str().expect("excerpt");
    assert!(!text.is_empty() && identifier.starts_with(text), "{text}");
    assert!(text.len() < identifier.len());
    Ok(())
}

/// Checks that the indexed word survives both budgets even when many
/// similar substrings precede it and the turn spans multiple chunks.
#[test_case("--conversation")]
#[test_case("--focused")]
fn a_long_answer_keeps_the_whole_word_match(mode: &str) -> TestResult {
    let log = format!(
        "user: Is there any news?\r\nassistant: {} The car is green.",
        "Her career is progressing. ".repeat(1400)
    );
    let hits = passages(
        &log,
        &["car", mode, "--turn-budget", "100", "--max-bytes", "480"],
    )?;
    let text = hits[0]["text"].as_str().expect("answer");
    assert!(text.contains("The car is green."), "{text}");
    assert_eq!(hits[0]["role"], "assistant");
    Ok(())
}

/// Checks that a common word early in one answer cannot consume the
/// entire byte allowance when a later sentence contains all the terms.
#[test]
fn byte_clipping_keeps_the_distinguishing_terms() -> TestResult {
    let log = format!(
        "user: When?\nassistant: The ferry is nearby. {}The ferry ticket refund was approved.",
        "Details. ".repeat(250)
    );
    let hits = passages(
        &log,
        &["ferry ticket refund", "--focused", "--max-bytes", "490"],
    )?;
    let text = hits[0]["text"].as_str().expect("answer");
    assert!(text.contains("ferry ticket refund"), "{text}");
    Ok(())
}

/// Checks that truncating the second indexed excerpt keeps its own match
/// and resolves only the dates that remain visible.
#[test]
fn indexed_excerpts_keep_their_own_matches() -> TestResult {
    let page = format!(
        "## 2025-03-01\nFerry.\n## 2025-03-02\nYesterday, {}the ferry left today.",
        "we waited. ".repeat(50)
    );
    let hits = passages(&page, &["ferry", "--turn-budget", "80", "--resolve-dates"])?;
    let second = &hits[1];
    let text = second["text"].as_str().expect("second excerpt");
    assert!(text.contains("the ferry left today."), "{text}");
    assert_eq!(
        second["resolved_dates"],
        json!([{"phrase": "today", "date": "2025-03-02"}])
    );
    Ok(())
}
