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

/// Selects focused passages under a per-page character limit.
fn focused(source: &str, query: &str, chars: usize) -> TestResult<Value> {
    passages(
        source,
        &[query, "--focused", "--turn-budget", &chars.to_string()],
    )
}

/// Returns the quoted text in display order.
fn texts(passages: &Value) -> Vec<&str> {
    passages
        .as_array()
        .expect("passages")
        .iter()
        .map(|passage| passage["text"].as_str().expect("text"))
        .collect()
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

/// Checks that an exact fit keeps both speakers, even when a relaxed
/// search matches only the common words in the question.
#[test_case(&["who are you", "--focused"], ""; "common words")]
#[test_case(&["tell me your job title", "--relaxed", "--focused"], ""; "rephrased question")]
#[test_case(&["librarian", "--focused"], "\n"; "matching reply")]
#[test_case(&["who are you", "--conversation"], "\n"; "final newline")]
#[test_case(&["who are you", "--conversation"], "\nuser: Where is the cafe?"; "another question")]
fn an_exact_fit_keeps_the_reply(args: &[&str], ending: &str) -> TestResult {
    let exchange = "user: Tell me, who are you?\nassistant: I am the café librarian.";
    let budget = exchange.chars().count().to_string();
    let page = format!("{exchange}{ending}");
    let hits = passages(&page, &[args, &["--turn-budget", &budget]].concat())?;
    assert_eq!(texts(&hits), [exchange]);
    assert_eq!(hits[0]["role"], "mixed");
    Ok(())
}

/// Checks that a short reply excerpt keeps the answer, including the
/// punctuation in a price and a URL. A speaker label alone is no answer.
#[test]
fn a_short_excerpt_can_include_part_of_the_reply() -> TestResult {
    let question = "user: Ferry?";
    let answer = "assistant: Tickets cost $12.50.  Book on boats.example.com.";
    let log = format!("{question}\n{answer} {}", "Bring ID. ".repeat(500));
    let tiny = focused(&log, "ferry", 25)?;
    assert_eq!(texts(&tiny), [question]);
    let clarification =
        format!("{question}\nassistant: Should I book the train instead?\nuser: Yes.");
    let tiny = focused(&clarification, "ferry", 31)?;
    assert_eq!(texts(&tiny), [question]);
    let short = focused(&log, "ferry", 150)?;
    assert_eq!(short[0]["role"], "mixed");
    let text = short[0]["text"].as_str().expect("exchange");
    assert!(text.starts_with(&format!("{question}\n{answer}")), "{text}");
    assert!(text.chars().count() <= 150);
    let hits = passages(&log, &["tickets", "--conversation"])?;
    let text = hits[0]["text"].as_str().expect("reply");
    assert!(text.contains(answer) && text.ends_with("..."), "{text}");
    Ok(())
}

/// Checks that an identifier takes priority over context. When even
/// the word is too long, the reader gets a prefix of the match.
#[test]
fn a_long_identifier_keeps_as_much_of_the_match_as_fits() -> TestResult {
    let identifier = "Abcdefg".repeat(40);
    let log = format!(
        "user: {} {identifier}?\nassistant: Yes.",
        "Notes. ".repeat(30)
    );
    let hits = focused(&log, &identifier, 300)?;
    let text = hits[0]["text"].as_str().expect("exchange");
    assert!(text.contains(&identifier), "{text}");
    assert!(text.contains("assistant: Yes."), "{text}");
    assert!(text.chars().count() <= 300);

    let hits = passages(&log, &[&identifier, "--max-bytes", "512"])?;
    let prefix = hits[0]["text"].as_str().expect("excerpt");
    assert!(
        !prefix.is_empty() && identifier.starts_with(prefix),
        "{prefix}"
    );
    assert!(prefix.len() < identifier.len());
    Ok(())
}

/// Checks that an unrelated answer cannot displace the matching exchange
/// or the user's decision after a suggestion.
#[test_case("luthier"; "matching question")]
#[test_case("workshop"; "matching answer")]
fn focused_context_keeps_the_reply_and_the_users_decision(query: &str) -> TestResult {
    let booking = format!(
        "user: How do I book the luthier?\nassistant: Call the workshop. {}Ask for Mara.",
        "Bring the instrument. ".repeat(32)
    );
    let decision = "user: I booked a different place near the river.";
    let log = format!(
        "user: Is the pool open?\nassistant: {}\n{booking}\n\
         {decision}\nassistant: Good choice.",
        "Open on weekdays. ".repeat(20)
    );
    let hits = focused(&log, query, booking.len())?;
    assert_eq!(texts(&hits), [booking.as_str()]);
    let next = format!("{booking}\nuser: Where is the station?");
    let hits = focused(&next, query, booking.len())?;
    assert_eq!(texts(&hits), [booking.as_str()]);
    let hits = focused(&log, query, log.len())?;
    let text = texts(&hits).join("\n");
    assert!(text.contains(&format!("{booking}\n{decision}")), "{text}");
    assert!(!text.contains("weekdays"), "{text}");
    Ok(())
}

/// A suggestion is not the user's choice. When a long reply needs
/// clipping, keep the decision that followed it in the same passage.
#[test_case("reunion", "assistant: Reserve the theater."; "matching question")]
#[test_case("theater", "assistant: Reserve the theater."; "matching suggestion")]
#[test_case("reunion", "assistant: Reserve the theater for the reunion."; "repeated topic")]
fn a_clipped_suggestion_keeps_the_users_correction(query: &str, answer: &str) -> TestResult {
    let question = "user: Where should I book the reunion?";
    let decision = "user: I chose the park instead.";
    let log = format!(
        "{question}\n{answer} {}\n{decision}",
        "There is ample seating. ".repeat(20)
    );
    let budget = question.len() + answer.len() + decision.len() + 20;
    let hits = focused(&log, query, budget)?;
    let quoted = hits[0]["text"].as_str().expect("exchange");
    assert!(
        quoted.starts_with(&format!("{question}\n{answer}")),
        "{quoted}"
    );
    assert!(quoted.ends_with(decision), "{quoted}");
    assert!(quoted.len() <= budget);
    Ok(())
}

/// A long matching turn can introduce a clarification or supply the update.
#[test_case("user: My ferry ticket is wrong.", "\nassistant: Where?\nuser: The return date.", "The return date."; "long request")]
#[test_case("user: Is the ferry booked?\nassistant: Yes.\nuser: The ferry was cancelled.", "", "The ferry was cancelled."; "long correction")]
fn a_long_turn_keeps_the_users_update(before: &str, after: &str, update: &str) -> TestResult {
    let log = format!(
        "{before} {}{after}",
        "We need to change our plans. ".repeat(24)
    );
    let hits = focused(&log, "ferry", 160)?;
    let text = texts(&hits).join("\n");
    assert!(text.contains(update), "{text}");
    Ok(())
}

/// Checks that unrelated dialogue cannot displace a complete exchange
/// even when the questions have several words in common.
#[test_case("submitted", "## Transport\n"; "matched question")]
#[test_case("thesis", "## Transport\n"; "matched reply")]
#[test_case("Tell me about the paper", ""; "shared question prefix")]
fn unrelated_dialogue_leaves_room_for_a_complete_exchange(
    query: &str,
    heading: &str,
) -> TestResult {
    let exchange = format!(
        "user: Tell me about the paper I submitted today.\n\
         assistant: Your defense is June 9. {}Your thesis was approved.",
        "Read the instructions. ".repeat(64)
    );
    let log = format!(
        "{exchange}\n{heading}user: Tell me about the trains.\nassistant: {}",
        "Ticket sales are open. ".repeat(140)
    );
    let hits = passages(&log, &[query, "--any", "--focused"])?;
    let text = hits[0]["text"].as_str().expect("exchange");
    assert!(text.contains(&exchange), "{text}");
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

/// A second session and a policy outside the passage limit should not
/// displace the answer to a clarification.
#[test_case(""; "two sessions")]
#[test_case("## Terms\nThe studio closes at noon on weekends. Please contact the manager before booking a place."; "no slot for policy")]
fn another_session_leaves_room_for_the_users_answer(policy: &str) -> TestResult {
    let exchange = "user: Can we reschedule my studio visit?\nassistant: Which day is best?\nuser: Friday afternoons.";
    let log = format!(
        "## Booking\n{exchange}\n## Travel\nuser: How do I get to the studio?\nassistant: Take the train to the last stop."
    );
    let hits = passages(
        &format!("{log}\n{policy}"),
        &[
            "studio",
            "--focused",
            "--passages",
            "2",
            "--turn-budget",
            &log.len().to_string(),
        ],
    )?;
    let text = texts(&hits).join("\n");
    assert!(text.contains(exchange), "{text}");
    assert!(
        text.contains("get to the studio?\nassistant: Take the train"),
        "{text}"
    );
    Ok(())
}

/// A matching answer needs its question. A new question needs its reply.
#[test_case("", "assistant: When is the workshop?\nuser: Friday.", "\nassistant: Thanks.", "Friday"; "clarification")]
#[test_case("", "Alice: When is the workshop?\nBob: Friday.", "\nAlice: Thanks.", "Friday"; "named speakers")]
#[test_case("assistant: Is it ready?\n", "user: Who leads the expedition?\nassistant: The guide is Laura.", "", "expedition"; "new question")]
fn a_short_excerpt_keeps_the_right_exchange(
    before: &str,
    exchange: &str,
    after: &str,
    query: &str,
) -> TestResult {
    let hits = focused(&format!("{before}{exchange}{after}"), query, exchange.len())?;
    assert_eq!(texts(&hits), [exchange]);
    Ok(())
}

/// A separate exchange can complete a match, but its confirmations
/// should not displace a policy when neither matching reply is visible.
#[test_case("user: Cancel it, please. Thanks for checking with me before proceeding."; "one turn")]
#[test_case("user: Cancel it, please.\nuser: How do I get a refund for the return trip?"; "two turns")]
fn a_confirmation_needs_its_exchange(answer: &str) -> TestResult {
    let first = "user: Does the ferry run today?\nassistant: Yes.";
    let question =
        "assistant: Should I cancel the ferry reservation or move it to next Monday instead?";
    let reply =
        "assistant: I can refund the ferry reservation after the agent confirms the cancellation.";
    let policy = "## Terms\nThe ferry runs weekdays except on public holidays.";
    let log = format!("{first}\n## Change\n{question}\n{answer}\n{reply}\n{policy}");
    let budget = (first.len() + 1 + answer.len()).to_string();
    let hits = passages(
        &log,
        &[
            "ferry",
            "--focused",
            "--passages",
            "2",
            "--turn-budget",
            &budget,
        ],
    )?;
    assert_eq!(texts(&hits), [first, policy]);
    Ok(())
}

/// The excerpt budget belongs to the passages that the reader can see.
#[test_case(1, ""; "only the primary exchange")]
#[test_case(2, "user: The timeline includes a stop at every major port, starting with London."; "another match")]
fn an_outline_preserves_the_visible_exchanges(limit: usize, stop: &str) -> TestResult {
    let trip = format!(
        "user: Where did we go?\nassistant: Timeline of the trip. {}We arrived in Lisbon.",
        "We sailed overnight. ".repeat(26)
    );
    let mut log = trip.clone();
    let mut expected = vec![trip.as_str()];
    if !stop.is_empty() {
        log.push_str("\n## Ports\n");
        log.push_str(stop);
        expected.push(stop);
    }
    log.push_str("\n## Later\nuser: It was warm.\nassistant: OK.\nuser: We waited at the station before heading to the port.");
    let budget = expected.join("\n").len().to_string();
    let hits = passages(
        &log,
        &[
            "timeline",
            "--focused",
            "--outline",
            "--passages",
            &limit.to_string(),
            "--turn-budget",
            &budget,
        ],
    )?;
    assert_eq!(texts(&hits), expected);
    Ok(())
}

/// A matching policy has priority over a follow-up that only supplies context.
#[test]
fn an_answer_to_a_clarification_cannot_clip_a_policy() -> TestResult {
    let exchange = "user: Is the ferry running?\nassistant: Which day?";
    let policy = "## Terms\nFerry service is available on weekdays during the summer. It ends this Thursday.";
    let log = format!("{exchange}\nuser: Friday with a bicycle.\n{policy}");
    let hits = focused(&log, "ferry", exchange.len() + 1 + policy.len())?;
    assert_eq!(texts(&hits), [exchange, policy]);
    Ok(())
}

/// A clarification and confirmation form one passage, leaving the
/// second slot for the written policy.
#[test]
fn a_connected_exchange_leaves_a_slot_for_the_policy() -> TestResult {
    let exchange =
        "user: Ferry booking?\nassistant: Which day?\nuser: Friday.\nassistant: Ferry confirmed.";
    let policy =
        "## Terms\nFerry ticket sales end at the end of this month, subject to availability.";
    let log = format!("{exchange}\n{policy}");
    let hits = passages(&log, &["ferry", "--focused", "--passages", "2"])?;
    assert_eq!(texts(&hits), [exchange, policy]);
    Ok(())
}

/// Users can answer a question or counter a suggestion without
/// repeating the topic. Keep that decision in the same exchange.
#[test_case("Which day works?", "", 0, true; "clarification")]
#[test_case("Which day works?", "", 1, false; "one character short")]
#[test_case("Which day works?", "## Other plans\n", 0, false; "new topic")]
#[test_case("I suggest Monday.", "", 0, true; "counterproposal")]
fn a_follow_up_keeps_the_users_decision(
    reply: &str,
    heading: &str,
    shortfall: usize,
    keep: bool,
) -> TestResult {
    let exchange = format!("user: Could we move my piano lesson?\nassistant: {reply}");
    let answer = "user: Friday after the matinée.";
    let log = format!("{exchange}\n{heading}{answer}\nassistant: Great.\nuser: How is traffic?");
    let budget = exchange.chars().count() + 1 + answer.chars().count() - shortfall;
    let hits = focused(&log, "piano", budget)?;
    let expected = if keep {
        format!("{exchange}\n{answer}")
    } else {
        exchange
    };
    assert_eq!(texts(&hits), [expected]);
    Ok(())
}

/// Checks that long replies survive even when the overall budget is
/// slightly below the sum of the page limits.
#[test]
fn a_generous_context_budget_keeps_long_replies() -> TestResult {
    // Use enough pages to reach lower-ranked replies. Every reply fits
    // even if its share of the overall budget is one character short.
    const PAGES: usize = 12;
    const TURN_CHARS: usize = 4_000;
    let sandbox = Sandbox::wiki()?;
    let header = "user: Ferry report?\nassistant: ";
    let exchange = format!("{header}{}", "x".repeat(TURN_CHARS - header.len() - 1));
    for page in 1..=PAGES {
        fs::write(sandbox.work().join(format!("log{page}.md")), &exchange)?;
    }
    let total = PAGES * TURN_CHARS;
    for budget in [total, total - 1] {
        let result = document(
            &sandbox,
            &[
                "search",
                "ferry",
                "--limit",
                &PAGES.to_string(),
                "--turn-budget",
                &TURN_CHARS.to_string(),
                "--context-budget",
                &budget.to_string(),
            ],
        )?;
        let hits = result["results"].as_array().expect("results");
        assert_eq!(hits.len(), PAGES);
        for hit in hits {
            assert_eq!(hit["passages"][0]["text"], exchange);
        }
    }
    Ok(())
}

/// Checks that conversations and unlabelled prose share one character budget.
#[test_case(400; "room for both excerpts")]
#[test_case(2; "one character per source")]
fn context_budget_counts_passages_across_pages(budget: usize) -> TestResult {
    let details = "雪".repeat(400);
    let sandbox = wiki(&[
        (
            "chat.md",
            &format!("user: What is the forecast?\nassistant: {details}\n"),
        ),
        ("notes.md", &format!("Forecast: {details}\n")),
    ])?;
    let args = [
        "search",
        "forecast",
        "--context-budget",
        &budget.to_string(),
    ];
    let report = document(&sandbox, &args)?;
    let hits = report["results"].as_array().expect("results");
    assert_eq!(hits.len(), 2);
    let mut characters = 0;
    for hit in hits {
        let text = texts(&hit["passages"]).join("\n");
        if budget >= "forecast".len() * hits.len() {
            assert!(text.to_lowercase().contains("forecast"), "{hit}");
        } else {
            assert!(!text.is_empty(), "{hit}");
        }
        characters += text.chars().count();
    }
    assert!(characters <= budget, "{report}");
    Ok(())
}

/// Checks that a clipped reply keeps the original event ahead of an unrelated follow-up.
#[test]
fn a_focused_reply_keeps_the_original_event() -> TestResult {
    let event = "user: I submitted it today.";
    let exchange = format!(
        "{event}\nAI:\n{} Congratulations on your thesis defense!",
        "x".repeat(600)
    );
    let complete = passages(&exchange, &["thesis defense", "--focused"])?;
    assert_eq!(texts(&complete), [exchange.as_str()]);

    let follow_up = format!("{exchange}\nuser: Is the train on time?");
    for (page, budget) in [(&exchange, exchange.len() - 1), (&follow_up, 520)] {
        let hits = focused(page, "thesis defense", budget)?;
        let text = texts(&hits).join("\n");
        assert!(text.starts_with(&format!("{event}\nAI:\n")), "{text}");
        assert!(text.contains("thesis defense"), "{text}");
        assert!(!text.contains("train"), "{text}");
        assert!(text.chars().count() <= budget, "{text}");
    }
    Ok(())
}

/// More room for a reply should not cut off an answer that already fit.
#[test]
fn a_larger_budget_keeps_the_answer() -> TestResult {
    // Both budgets fit the question and the key sentence, but neither
    // fits the entire reply. The answer comes after a long introduction.
    let chat = format!(
        "user: Ferry timetable? {}\nassistant: {} Boarding starts at noon. {}",
        "x".repeat(2_730),
        "y".repeat(750),
        "z".repeat(800)
    );
    for budget in [3_900, 4_000] {
        let turns = focused(&chat, "ferry", budget)?;
        let text = turns[0]["text"].as_str().expect("exchange");
        assert!(text.contains("Boarding starts at noon"), "{text}");
    }
    Ok(())
}

/// A second match outside the only citation cannot use the reply's space.
#[test_case("## Return trip"; "another section")]
#[test_case("user: Lunch?\nassistant: At the cafe."; "intervening exchange")]
fn a_hidden_match_leaves_room_for_the_reply(between: &str) -> TestResult {
    let budget = 1_000;
    let instructions = "Bring your ticket. ".repeat(32);
    let log = format!(
        "## Booking\nuser: When does the harbor ferry leave?\n\
         assistant: {instructions}Boarding starts at noon. {instructions}\n\
         {between}\nuser: Does the ferry take bikes? {}",
        "We are a large group. ".repeat(16)
    );
    let hits = passages(
        &log,
        &[
            "harbor ferry",
            "--blend",
            "--focused",
            "--passages",
            "1",
            "--turn-budget",
            &budget.to_string(),
        ],
    )?;
    let text = hits[0]["text"].as_str().expect("exchange");
    assert!(text.contains("Boarding starts at noon"), "{text}");
    assert!(text.chars().count() <= budget, "{text}");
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
    let args = [
        query,
        "--blend",
        "--focused",
        "--turn-budget",
        &cap.to_string(),
    ];
    let turns = passages(&chat, &args)?;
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

/// Checks that extra context respects both date bounds and that dates in
/// a neighboring section resolve against its own heading.
#[test]
fn extra_context_stays_within_the_date_range() -> TestResult {
    let booking = "## 2024-03-10\nuser: I reserved two seats yesterday.";
    let exchange = "user: When does the ferry leave?\nassistant: At noon.";
    let trip = format!(
        "---\nevent_date: 2024-03-10\n---\n## 2024-03-09\nuser: The bus is unavailable.\n\
         {booking}\n## 2024-03-11\n{exchange}\n## 2024-03-12\nuser: We left at midnight.\n"
    );
    let args = ["ferry", "--after", "2024-03-10"];
    let neighbors = [
        "--neighbors",
        "2",
        "--before",
        "2024-03-12",
        "--resolve-dates",
    ];
    let hits = passages(&trip, &[&args[..], &neighbors].concat())?;
    assert_eq!(
        texts(&hits),
        [format!("{booking}\n## 2024-03-11\n{exchange}")]
    );
    assert_eq!(hits[0]["event_date"], "2024-03-11");
    assert_eq!(
        hits[0]["resolved_dates"],
        json!([{"phrase": "yesterday", "date": "2024-03-09"}])
    );

    let dialogue = ["--conversation", "--as-of", "2024-03-11"];
    let hits = passages(&trip, &[&args[..], &dialogue].concat())?;
    assert_eq!(texts(&hits), [exchange]);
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
    let budget = prefix.len().to_string();
    let hits = passages(
        &log,
        &["ferry", "--turn-budget", &budget, "--resolve-dates"],
    )?;
    assert_eq!(hits[0]["text"], prefix);
    assert!(hits[0].get("resolved_dates").is_none());
    Ok(())
}

/// Checks that the byte limit drops derived dates before clipping the source text.
#[test]
fn the_source_exchange_takes_priority_over_derived_dates() -> TestResult {
    let exchange = "user: I bought ferry tickets yesterday.\nassistant: Thanks!";
    let log = format!("## [2024-03-11] Booking\n{exchange}\n");
    let sandbox = wiki(&[("log.md", &log)])?;
    let args = ["search", "ferry", "--conversation", "--json"];
    let plain = sandbox.run(&args)?;
    assert!(plain.status.success(), "{plain}");
    let overhead = plain.stdout.len() - exchange.len();
    let limited = |room: usize| -> TestResult<Value> {
        let budget = overhead + room;
        let options = ["--resolve-dates", "--max-bytes", &budget.to_string()];
        let output = sandbox.run(&[&args[..], &options].concat())?;
        assert!(output.status.success(), "{output}");
        assert!(output.stdout.len() <= budget);
        let mut report: Value = serde_json::from_str(&output.stdout)?;
        assert_eq!(report["summary"]["truncated"], true);
        let hit = &mut report["results"][0]["passages"][0];
        assert!(hit.get("resolved_dates").is_none());
        Ok(hit["text"].take())
    };
    assert_eq!(limited(exchange.len())?, exchange);
    let clipped = limited("ferry".len())?;
    let text = clipped.as_str().expect("excerpt");
    assert!(
        text.contains("ferry") && !text.contains("yesterday"),
        "{text}"
    );
    Ok(())
}

/// Checks that dialogue cannot replace the source of a match in an
/// introduction or pull in a section excluded by a raw query.
#[test_case(&["tickets", "--conversation"]; "introduction only")]
#[test_case(&["tickets ferry", "--conversation"]; "introduction and turn")]
#[test_case(&["ferry NOT cancelled", "--raw", "--focused"]; "excluded term")]
fn conversation_keeps_the_matching_section(args: &[&str]) -> TestResult {
    let active = "## Active\nTickets cost $4.\nuser: The ferry is running.\nassistant: OK.";
    let log = format!(
        "{active}\n## Archived\nuser: The ferry is not running, cancelled.\nassistant: Fine.\n"
    );
    let hits = passages(&log, args)?;
    assert_eq!(texts(&hits), [active]);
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
    assert_eq!(hits[0]["role"], "user");
    assert_eq!(hits[0]["heading"], "### Notes");
    assert_eq!(hits[0]["event_date"], "2024-03-10");
    assert_eq!(hits[0]["line_end"], 7);
    assert_eq!(
        texts(&hits),
        ["user: The ferry booking is saved here.\n~~~\n## [2025-06-07]\nassistant: example\n~~~"]
    );
    Ok(())
}

/// Checks that passage and byte limits keep the strongest exchange
/// even if another exchange comes first in the requested order.
#[test]
fn limits_prioritize_the_best_exchange() -> TestResult {
    let booking = "user: Where is the ferry ticket?\nassistant: In your inbox.";
    let departure = "user: Is the ferry schedule on the ticket?\nassistant: Yes.";
    let log = format!(
        "## 2025-01-01\nuser: Take the ferry.\n## 2025-02-01\n{booking}\n## 2025-03-01\n{departure}\n"
    );
    let sandbox = wiki(&[("log.md", &log)])?;
    let args = [
        "search",
        "ferry schedule ticket",
        "--any",
        "--conversation",
        "--json",
    ];
    let search = |options: &[&str]| -> TestResult<(Value, usize)> {
        let output = sandbox.run(&[&args[..], options].concat())?;
        assert!(output.status.success(), "{output}");
        assert_eq!(output.stderr, "");
        Ok((serde_json::from_str(&output.stdout)?, output.stdout.len()))
    };

    let (one, budget) = search(&["--passages", "1"])?;
    let (two, _) = search(&["--passages", "2"])?;
    let (limited, bytes) = search(&[
        "--order",
        "chronological",
        "--max-bytes",
        &budget.to_string(),
    ])?;
    assert!(bytes <= budget);
    assert_eq!(limited["summary"]["truncated"], true);
    for (report, expected) in [
        (one, &[departure][..]),
        (two, &[booking, departure]),
        (limited, &[departure]),
    ] {
        let hits = &report["results"][0]["passages"];
        assert_eq!(texts(hits), expected);
        assert!(
            hits.as_array()
                .expect("passages")
                .iter()
                .all(|hit| hit["role"] == "mixed")
        );
    }
    Ok(())
}

/// Checks that a policy under its own heading stays separate from the
/// related exchange. Comments and later revisions cannot supply turns.
#[test]
fn focused_search_keeps_the_match_and_the_related_exchange() -> TestResult {
    let exchange = "user: I paid $20 for the ferry.\nassistant: Here are the terms.";
    let policy = "### Terms\nThe ferry refund takes three days.";
    let log = format!(
        "## 2024-03-11\n{exchange}\n### Notes\n\
         <!--\nuser: I paid $50 for the ferry.\nassistant: Noted.\n-->\n{policy}\n\
         ## 2024-03-12\nuser: My ferry refund took a week.\n"
    );
    let sandbox = wiki(&[("log.md", &log)])?;
    let saved = sandbox.run(&["update", "--snapshot"])?;
    assert!(saved.status.success(), "{saved}");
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
    let hits = &result["results"][0]["passages"];
    assert_eq!(texts(hits), [exchange, policy]);
    assert_eq!(hits[0]["role"], "mixed");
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

/// Checks that listing the same exchange twice leaves room for a policy.
/// A following speaker must not cost the policy its preceding context.
#[test_case(""; "last section")]
#[test_case("\n\nuser: Lunch?\nassistant: Noon."; "another speaker follows")]
fn repeated_exchanges_leave_room_for_a_policy(follow_up: &str) -> TestResult {
    let exchange = "user: Ferry?\nassistant: Ferry.";
    let policy = "## Tickets\nThe ferry costs $20.";
    let terms = format!("## Terms\nBicycles included.\n{policy}");
    let log = format!("{exchange}\n## More\n{exchange}\n{terms}{follow_up}");
    let args = ["ferry", "--focused", "--passages", "3"];
    let hits = passages(&log, &args)?;
    assert_eq!(texts(&hits), [exchange, exchange, policy]);
    let hits = passages(&log, &[&args[..], &["--neighbors", "1"]].concat())?;
    assert_eq!(texts(&hits), [exchange, exchange, &terms]);
    Ok(())
}

/// Checks that the remaining space after a conversation can still quote
/// the price from a long policy, even if another speaker follows it.
#[test_case("## Hours\nFerry until noon.\n", ""; "two policies")]
#[test_case("", "\nuser: Lunch?\nassistant: Noon."; "another speaker follows")]
fn a_long_policy_keeps_the_matched_price(hours: &str, follow_up: &str) -> TestResult {
    let exchange = "user: Ferry?\nassistant: Ferry.";
    let price = "The ferry costs $20.";
    let notes = "Bring ID. ".repeat(10);
    let budget = 80 + hours.len();
    let args = [
        "ferry",
        "--focused",
        "--turn-budget",
        &budget.to_string(),
        "--passages",
        "3",
    ];
    for policy in [format!("{price} {notes}"), format!("{notes}{price}")] {
        let log = format!("{exchange}\n{hours}## Tickets\n{policy}{follow_up}");
        let hits = passages(&log, &args)?;
        let excerpts = texts(&hits);
        assert_eq!(excerpts[0], exchange);
        assert!(excerpts.last().expect("policy").contains(price), "{hits}");
        assert!(excerpts.join("\n").chars().count() <= budget, "{hits}");
    }
    Ok(())
}

/// Checks that a speaker after the matching policy stays outside its citation.
#[test]
fn a_later_exchange_leaves_the_policy_intact() -> TestResult {
    let header = "---\r\ndesc: Island ferry\r\n---\r\n## Questions\r\n";
    let exchange = "user: Island ferry tickets were expensive.\r\nassistant: Let me check.";
    let policy = "## 2025-03-11 Tickets\r\nThe ferry cost €20 yesterday.";
    let log = format!("{header}{exchange}\r\n{policy}\r\nuser: Lunch today?\r\nassistant: Noon.");
    let hits = passages(
        &log,
        &["ferry", "--focused", "--passages", "3", "--resolve-dates"],
    )?;
    assert_eq!(
        texts(&hits),
        [exchange.replace("\r\n", "\n"), policy.replace("\r\n", "\n")]
    );
    assert_eq!(hits[0]["role"], "mixed");
    let hit = &hits[1];
    assert!(hit.get("role").is_none());
    assert_eq!(hit["line_start"], 7);
    assert_eq!(hit["line_end"], 8);
    let start = log.find(policy).expect("policy");
    assert_eq!(hit["byte_start"], start);
    assert_eq!(hit["byte_end"], start + policy.len());
    assert_eq!(
        hit["resolved_dates"],
        json!([{"phrase": "yesterday", "date": "2025-03-10"}])
    );
    Ok(())
}

/// Checks that a short outline still reaches the final stop and that an
/// allowance for the entire voyage preserves every turn.
#[test_case("--conversation", false; "conversation")]
#[test_case("--focused", false; "short departure")]
#[test_case("--focused", true; "long account of departure")]
fn an_outline_uses_the_whole_trip(mode: &str, long_reply: bool) -> TestResult {
    let details = "The crew took readings of the wind and tides. ".repeat(8);
    let crossing = format!("user: We kept sailing south. {details}\nassistant: Duly noted.\n");
    let departure = if long_reply {
        format!(
            "user: When did we leave?\nassistant: Our voyage began in Lisbon. {details}{details}"
        )
    } else {
        "user: Our voyage began in Lisbon.\nassistant: Safe travels.".to_owned()
    };
    let log = format!(
        "{departure}\n{}user: We finally arrived in Dakar. {details}\nassistant: Welcome ashore.",
        crossing.repeat(8)
    );
    let args = [
        "Summarize our voyage",
        "--blend",
        "--outline",
        mode,
        "--turn-budget",
    ];
    let full = passages(&log, &[&args[..], &[&log.len().to_string()]].concat())?;
    assert_eq!(texts(&full), [log.as_str()]);
    let short = passages(&log, &[&args[..], &["600"]].concat())?;
    let outline = texts(&short).join("\n");
    assert!(outline.chars().count() <= 600, "{outline}");
    let (_, later) = outline.split_once("Lisbon").expect("departure");
    assert!(
        later.contains("user: We finally arrived in Dakar."),
        "{outline}"
    );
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
    let args = [
        "Summarize ferry refunds",
        "--blend",
        "--focused",
        "--outline",
    ];
    let hits = passages(&page, &args)?;
    let text = texts(&hits).join("\n");
    assert!(
        text.contains("three days") && text.contains("Friday"),
        "{text}"
    );
    assert_eq!(text.contains(question), related, "{text}");
    Ok(())
}

/// Checks that dated exchanges within a single page run earliest first.
#[test_case(&["ferry bus", "--any", "--conversation", "--order", "chronological", "--max-bytes", "4096"])]
#[test_case(&["Summarize ferry bus", "--any", "--outline"])]
fn dated_turns_follow_the_timeline(args: &[&str]) -> TestResult {
    let log = "## 2025-03-01\nuser: Tell me about it.\nassistant: The ferry costs $12.50.\n\
               ## 2025-01-01\nuser: Tell me about the bus.\nassistant: It costs $18.\n";
    let hits = passages(log, args)?;
    assert_eq!(hits[0]["event_date"], "2025-01-01");
    assert_eq!(hits[1]["event_date"], "2025-03-01");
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
    let hits = passages(&line, &[&["cafe"][..], options].concat())?;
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

/// Checks that focused selection reserves a concise excerpt for a turn
/// covering a distinct query term before higher-scoring redundant turns
/// exhaust `--turn-budget`, prefers the uncovered sentence when clipping that
/// turn, and tracks coverage beyond 64 query terms.
#[test]
fn focused_selection_reserves_uncovered_query_terms_before_redundant_hits() -> TestResult {
    let pad = "Routine harbor logistics notes recorded during shift handover. ".repeat(3);
    let log = format!(
        "user: Completed the final ferry review on May 3 after checking every hatch. {pad}\n\
         assistant: Recorded the final ferry review completion.\n\
         user: {pad}Reviewed the completed final ferry review checklist item two.\n\
         assistant: Logged checklist item two.\n\
         user: {pad}Reviewed the completed final ferry review checklist item three.\n\
         assistant: Logged checklist item three.\n\
         user: Final ferry review ferry review checklist notes. {} Copper booked March 1.\n\
         assistant: Noted the copper booking.\n",
        "Final ferry review schedule details repeated here. ".repeat(12)
    );
    // Tight budget fits the primary exchange plus one reserved coverage turn
    // for "copper" even though two redundant 4-term "completed final ferry
    // review" turns outscore it and the coverage turn itself is > 480 chars
    // with redundant "final ferry review" sentences before "Copper booked March 1.".
    let tight = passages(
        &log,
        &[
            "copper completed final ferry review",
            "--focused",
            "--any",
            "--turn-budget",
            "860",
        ],
    )?;
    let tight_joined = texts(&tight).join("\n");
    assert!(
        tight_joined.contains("May 3"),
        "expected primary endpoint: {tight_joined}"
    );
    assert!(
        tight_joined.contains("Copper booked March 1."),
        "expected clipped coverage excerpt to retain uncovered term: {tight_joined}"
    );

    // An oversized single-sentence turn carrying both a redundant anchor and
    // an uncovered term must center on the uncovered term when clipped alongside
    // another uncovered turn.
    let single_sentence = format!(
        "user: Completed the final ferry review on May 3.\n\
         assistant: Noted.\n\
         user: Ferry review {}Copper booked March 1?\n\
         user: Zinc manifest ready.\n",
        "harbor notes ".repeat(44)
    );
    let both = passages(
        &single_sentence,
        &[
            "copper zinc completed final ferry review",
            "--focused",
            "--any",
            "--turn-budget",
            "680",
        ],
    )?;
    let both_joined = texts(&both).join("\n");
    assert!(
        both_joined.contains("Copper booked March 1?"),
        "expected oversized coverage turn to center on uncovered copper: {both_joined}"
    );
    assert!(
        both_joined.contains("Zinc manifest ready."),
        "expected second uncovered turn zinc: {both_joined}"
    );

    // Coverage tracking must not truncate at 64 query terms.
    let extra_terms: Vec<String> = (1..=66).map(|n| format!("qterm{n}")).collect();
    let long_query = format!(
        "completed final ferry review {} zirkon",
        extra_terms.join(" ")
    );
    let long_log = format!(
        "user: Completed the final ferry review on May 3. {pad}\n\
         assistant: Recorded completion.\n\
         user: {pad}Completed final ferry review check two?\n\
         assistant: Logged two.\n\
         user: {pad}Completed final ferry review check three.\n\
         assistant: Logged three.\n\
         user: Zirkon calibration finished April 9.\n\
         assistant: Noted.\n"
    );
    let many = passages(
        &long_log,
        &[&long_query, "--focused", "--any", "--turn-budget", "520"],
    )?;
    let many_joined = texts(&many).join("\n");
    assert!(
        many_joined.contains("Zirkon calibration finished April 9."),
        "expected term beyond index 64 to be covered: {many_joined}"
    );
    Ok(())
}

/// Checks that expanding a clipped coverage turn with spare budget never drops
/// its previously reserved uncovered evidence and recovers clipped tail detail
/// once enough spare budget is available.
#[test]
fn focused_coverage_expansion_preserves_reserved_evidence() -> TestResult {
    let pad = "Routine harbor logistics notes recorded during shift handover. ".repeat(3);
    let detail = "Harbor inspection commentary for archive records. ".repeat(11);
    let log = format!(
        "user: Completed the final ferry review on May 3. {pad}\n\
         assistant: Recorded the review.\n\
         user: {pad}Completed final ferry review checklist item two.\n\
         assistant: Logged item two.\n\
         user: Final ferry review ferry review checklist. {detail}Quartz seal verified April 4. {detail}Tail manifest confirmation nine.\n\
         assistant: Logged quartz note.\n"
    );

    // Tight budget clips the coverage turn around "Quartz seal verified April 4."
    // and omits the distant tail.
    let tight = passages(
        &log,
        &[
            "quartz completed final ferry review",
            "--focused",
            "--any",
            "--turn-budget",
            "820",
        ],
    )?;
    let tight_joined = texts(&tight).join("\n");
    assert!(
        tight_joined.contains("Quartz seal verified April 4."),
        "expected tight budget to keep quartz: {tight_joined}"
    );
    assert!(
        !tight_joined.contains("Tail manifest confirmation nine."),
        "expected tight budget to clip distant tail: {tight_joined}"
    );

    // Slight budget increases must never drop "Quartz seal verified April 4."
    // when widening the clipped coverage excerpt.
    for budget in ["860", "920", "1100"] {
        let mid = passages(
            &log,
            &[
                "quartz completed final ferry review",
                "--focused",
                "--any",
                "--turn-budget",
                budget,
            ],
        )?;
        let mid_joined = texts(&mid).join("\n");
        assert!(
            mid_joined.contains("Quartz seal verified April 4."),
            "budget {budget} dropped reserved evidence: {mid_joined}"
        );
    }

    // Generous budget expands the clipped coverage turn to recover the tail.
    let wide = passages(
        &log,
        &[
            "quartz completed final ferry review",
            "--focused",
            "--any",
            "--turn-budget",
            "2600",
        ],
    )?;
    let wide_joined = texts(&wide).join("\n");
    assert!(
        wide_joined.contains("Quartz seal verified April 4."),
        "{wide_joined}"
    );
    assert!(
        wide_joined.contains("Tail manifest confirmation nine."),
        "expected spare-budget expansion to recover clipped tail: {wide_joined}"
    );
    Ok(())
}

/// Checks that an `as of` cutoff excludes future sessions while keeping eligible records.
#[test]
fn cutoff_excludes_future_updates() -> TestResult {
    let stale = "---\ntitle: Old Role\nevent_date: 2028-01-10\n---\n\
         user: My job title is junior analyst at Acme.\n\
         assistant: Noted your job title is junior analyst.\n";
    let updated = "---\ntitle: New Role\nevent_date: 2030-06-15\n---\n\
         user: Quick update: my job title changed to principal architect.\n\
         assistant: Congratulations!\n";
    let future = "---\ntitle: Future Role\nevent_date: 2031-02-01\n---\n\
         user: My job title is now retired advisor.\n\
         assistant: Congrats on retiring!\n";

    let sandbox = wiki(&[
        ("sessions/s1.md", stale),
        ("sessions/s2.md", updated),
        ("sessions/s3.md", future),
    ])?;
    let report = document(
        &sandbox,
        &[
            "search",
            "What is my job title as of 2030-09-01?",
            "--unit",
            "passage",
            "--blend",
            "--facets",
            "--conversation",
            "--focused",
            "--order",
            "adaptive",
            "--temporal-intent",
            "--support-aware",
            "--turn-budget",
            "4000",
        ],
    )?;
    let paths: Vec<&str> = report["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|r| r["path"].as_str().expect("path"))
        .collect();
    assert!(
        !paths.contains(&"sessions/s3.md"),
        "future session past as_of cutoff leaked: {paths:?}"
    );
    assert!(
        paths.contains(&"sessions/s2.md") && paths.contains(&"sessions/s1.md"),
        "eligible sessions missing: {paths:?}"
    );
    Ok(())
}

/// Checks that an exact supported `OnDate` match stays #1 and skips adaptive
/// Porter rescue, while an adjacent-day match does not veto a genuine missing
/// attribute rescue on a different day.
#[test]
fn on_date_preserves_supported_match() -> TestResult {
    let on_date_hit = "---\ntitle: Saturday Concert\nevent_date: 2023-04-15\n---\n\
         user: I went with Elena to the music event last night.\n\
         assistant: Sounds wonderful!\n";
    let other_day_morph = "---\ntitle: Musical Instruments\nevent_date: 2023-04-02\n---\n\
         user: I practiced musical scales and studied musicianship all afternoon.\n\
         assistant: Great practice session.\n";
    let sandbox = wiki(&[
        ("sessions/sat.md", on_date_hit),
        ("sessions/other.md", other_day_morph),
    ])?;
    let trace_path = sandbox.work().join(".wiki/trace_on_date.jsonl");
    let mut cmd = sandbox.command(&[
        "search",
        "Who did I go with to the music event last Saturday?",
        "--unit",
        "passage",
        "--blend",
        "--facets",
        "--conversation",
        "--focused",
        "--adaptive-stem",
        "--reference-date",
        "2023-04-22",
        "--order",
        "adaptive",
        "--support-aware",
        "--limit",
        "5",
        "--json",
        "--compact-json",
    ]);
    cmd.env("WIKI_SEARCH_TRACE", &trace_path);
    let out = sandbox.observe(cmd)?;
    assert!(out.status.success(), "{out}");
    let doc: Value = serde_json::from_str(&out.stdout)?;
    assert_eq!(doc["results"][0]["path"], "sessions/sat.md");
    let rec: Value = serde_json::from_str(fs::read_to_string(&trace_path)?.trim())?;
    assert_eq!(rec["stem"]["skip_reason"], "on_date_supported", "{rec}");
    assert!(rec["stem"].get("query_ms").is_none(), "{rec}");

    // An adjacent-day-only match must NOT veto rescuing a missing attribute.
    let adj_box = wiki(&[
        (
            "sessions/adj.md",
            "---\ntitle: Friday\nevent_date: 2023-04-14\n---\n\
             user: I visited the orchard yesterday.\n\
             assistant: Nice.\n",
        ),
        (
            "sessions/target.md",
            "---\ntitle: Invoice\nevent_date: 2023-04-15\n---\n\
             user: The orchard invoice arrived on Saturday.\n\
             assistant: Logged.\n",
        ),
    ])?;
    let adj_doc = document(
        &adj_box,
        &[
            "search",
            "orchard invoices last Saturday",
            "--unit",
            "passage",
            "--blend",
            "--conversation",
            "--focused",
            "--adaptive-stem",
            "--reference-date",
            "2023-04-22",
            "--support-aware",
            "--limit",
            "5",
        ],
    )?;
    let adj_paths: Vec<&str> = adj_doc["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter_map(|r| r["path"].as_str())
        .collect();
    assert!(
        adj_paths.contains(&"sessions/target.md"),
        "adjacent-day match must not block missing-attribute rescue: {adj_paths:?}"
    );
    Ok(())
}

/// Checks that `--adaptive-stem` produces identical output on a cold index and
/// after an unrelated `--stem` query warms `notes_porter_fts` (zero cache leakage).
#[test]
fn adaptive_stem_cold_warm_parity_is_cache_independent() -> TestResult {
    let pad = "Routine inventory note about crates and storage lanes. ".repeat(18);
    let page = format!(
        "user: {pad}I inspected the north orchard before sunrise.\n\
         assistant: Several nearby orchards published harvest schedules. {pad}\n\
         user: {pad}Send the rainfall summary later.\n"
    );
    let sandbox = wiki(&[("sessions/log.md", &page)])?;
    let args = [
        "search",
        "orchards",
        "--focused",
        "--any",
        "--adaptive-stem",
        "--limit",
        "1",
        "--turn-budget",
        "900",
        "--json",
        "--compact-json",
    ];
    let cold = sandbox.run(&args)?;
    assert!(cold.status.success(), "{cold}");

    // Warm notes_porter_fts via an unrelated explicit --stem query.
    let warm_build = sandbox.run(&["search", "harvest", "--stem", "--json"])?;
    assert!(warm_build.status.success(), "{warm_build}");

    let warm = sandbox.run(&args)?;
    assert!(warm.status.success(), "{warm}");
    assert_eq!(
        warm.stdout, cold.stdout,
        "unrelated --stem query must not alter a later --adaptive-stem answer"
    );
    Ok(())
}

/// Checks that `--adaptive-stem` requires a genuine missing-attribute stem match,
/// blocks unrelated posted-term distractors, honors `--candidates`, and enforces
/// `All`-mode conjunction semantics when not in `--any`/`--blend` mode.
#[test]
fn rescue_requires_missing_stem_and_respects_candidates_and_mode() -> TestResult {
    let mut pages: Vec<(String, String)> = vec![(
        "sessions/s00.md".to_owned(),
        "---\ntitle: Ledger\nevent_date: 2024-01-01\n---\n\
         user: The orchard ledger covers the north valley.\n\
         assistant: Recorded.\n"
            .to_owned(),
    )];
    for i in 1..=6 {
        let extra = if i == 4 {
            "user: We filed the orchard invoice for the autumn shipment.\n"
        } else {
            "user: We reviewed general orchard maps for the perimeter road.\n"
        };
        pages.push((
            format!("sessions/s{i:02}.md"),
            format!(
                "---\ntitle: Note {i}\nevent_date: 2024-01-{:02}\n---\n{extra}assistant: Noted.\n",
                i + 1
            ),
        ));
    }
    pages.push((
        "sessions/other_invoice.md".to_owned(),
        "---\ntitle: Dock\nevent_date: 2024-01-10\n---\n\
         user: The harbor invoice was paid on Tuesday.\n\
         assistant: Confirmed.\n"
            .to_owned(),
    ));
    let refs: Vec<(&str, &str)> = pages
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect();
    let sandbox = wiki(&refs)?;

    // 1. Missing attribute with zero Porter hits ("receipts") admits zero novel pages.
    let trace_absent = sandbox.work().join(".wiki/trace_absent.jsonl");
    let mut absent_cmd = sandbox.command(&[
        "search",
        "orchard receipts",
        "--unit",
        "passage",
        "--blend",
        "--conversation",
        "--focused",
        "--adaptive-stem",
        "--limit",
        "20",
        "--json",
        "--compact-json",
    ]);
    absent_cmd.env("WIKI_SEARCH_TRACE", &trace_absent);
    let absent_out = sandbox.observe(absent_cmd)?;
    assert!(absent_out.status.success(), "{absent_out}");
    let absent_trace: Value = serde_json::from_str(fs::read_to_string(&trace_absent)?.trim())?;
    assert_eq!(absent_trace["stem"]["admitted_limit"], 0, "{absent_trace}");

    // 2. Genuine missing-attribute inflection ("invoices" -> "invoice") in strict
    // All mode rescues ONLY "sessions/s04.md" (which has BOTH orchard AND invoice),
    // excluding "sessions/other_invoice.md" (missing orchard) and all orchard-only maps.
    let strict_doc = document(
        &sandbox,
        &[
            "search",
            "orchard invoices",
            "--unit",
            "passage",
            "--conversation",
            "--focused",
            "--adaptive-stem",
            "--limit",
            "20",
        ],
    )?;
    let strict_paths: Vec<&str> = strict_doc["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter_map(|r| r["path"].as_str())
        .collect();
    assert_eq!(
        strict_paths,
        vec!["sessions/s04.md"],
        "strict All-mode rescue must require primary conjunction and missing witness: {strict_paths:?}"
    );

    // 3. Explicit --candidates 1 cap is respected on Porter lookup (<= 1 rescued hit).
    let capped_doc = document(
        &sandbox,
        &[
            "search",
            "invoices",
            "--unit",
            "passage",
            "--any",
            "--conversation",
            "--focused",
            "--adaptive-stem",
            "--candidates",
            "1",
            "--limit",
            "5",
        ],
    )?;
    let capped_len = capped_doc["results"].as_array().expect("results").len();
    assert!(
        capped_len <= 1,
        "Porter lookup exceeded explicit --candidates 1 cap: {capped_doc}"
    );
    Ok(())
}

/// Checks that when baseline fills `--limit`, `--adaptive-stem` preserves exact
/// baseline page order and executes zero Porter queries; and when spare slots
/// exist under a tight `--context-budget`, rescue pages never steal baseline chars.
#[test]
fn full_baseline_preserves_page_order_and_shared_budget() -> TestResult {
    let mut pages: Vec<(String, String)> = Vec::new();
    for i in 1..=6 {
        pages.push((
            format!("sessions/m{i:02}.md"),
            format!(
                "---\ntitle: Stop {i}\nevent_date: 2024-02-{i:02}\n---\n\
                 user: Logged gallery stop {i} during the museum tour.\n\
                 assistant: Noted.\n"
            ),
        ));
    }
    pages.push((
        "sessions/m_inflected.md".to_owned(),
        "---\ntitle: Tour\nevent_date: 2024-02-20\n---\n\
         user: I visited the botanical annex and toured exhibits.\n\
         assistant: Nice.\n"
            .to_owned(),
    ));
    let refs: Vec<(&str, &str)> = pages
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect();
    let sandbox = wiki(&refs)?;

    for query in [
        "Order my museum visiting stops from earliest to latest",
        "Order my museum visiting stops from latest to earliest",
    ] {
        let base = document(
            &sandbox,
            &[
                "search",
                query,
                "--unit",
                "passage",
                "--blend",
                "--facets",
                "--conversation",
                "--focused",
                "--outline",
                "--order",
                "adaptive",
                "--limit",
                "6",
            ],
        )?;
        let trace_full = sandbox.work().join(".wiki/trace_full.jsonl");
        let _ = fs::remove_file(&trace_full);
        let mut cmd = sandbox.command(&[
            "search",
            query,
            "--unit",
            "passage",
            "--blend",
            "--facets",
            "--conversation",
            "--focused",
            "--outline",
            "--adaptive-stem",
            "--order",
            "adaptive",
            "--limit",
            "6",
            "--json",
            "--compact-json",
        ]);
        cmd.env("WIKI_SEARCH_TRACE", &trace_full);
        let out = sandbox.observe(cmd)?;
        assert!(out.status.success(), "{out}");
        let adaptive: Value = serde_json::from_str(&out.stdout)?;
        let base_paths: Vec<&str> = base["results"]
            .as_array()
            .expect("results")
            .iter()
            .filter_map(|r| r["path"].as_str())
            .collect();
        let adaptive_paths: Vec<&str> = adaptive["results"]
            .as_array()
            .expect("results")
            .iter()
            .filter_map(|r| r["path"].as_str())
            .collect();
        assert_eq!(adaptive_paths, base_paths, "query={query}");
        let rec: Value = serde_json::from_str(fs::read_to_string(&trace_full)?.trim())?;
        assert_eq!(rec["stem"]["skip_reason"], "full_baseline", "{rec}");
        assert!(rec["stem"].get("query_ms").is_none(), "{rec}");
    }

    // Tight --context-budget preserves the baseline prefix verbatim (scores and
    // passages) and spends only unused remainder on appended rescue pages.
    let tight_base = document(
        &sandbox,
        &[
            "search",
            "museum visiting",
            "--unit",
            "passage",
            "--blend",
            "--conversation",
            "--focused",
            "--limit",
            "10",
            "--turn-budget",
            "120",
            "--context-budget",
            "200",
        ],
    )?;
    let tight_adaptive = document(
        &sandbox,
        &[
            "search",
            "museum visiting",
            "--unit",
            "passage",
            "--blend",
            "--conversation",
            "--focused",
            "--adaptive-stem",
            "--limit",
            "10",
            "--turn-budget",
            "120",
            "--context-budget",
            "200",
        ],
    )?;
    let base_arr = tight_base["results"].as_array().expect("base results");
    let adapt_arr = tight_adaptive["results"]
        .as_array()
        .expect("adaptive results");
    assert_eq!(&adapt_arr[..base_arr.len()], base_arr.as_slice());
    let total_chars: usize = adapt_arr
        .iter()
        .flat_map(|r| r["passages"].as_array().expect("passages"))
        .map(|p| p["text"].as_str().expect("text").chars().count())
        .sum();
    assert!(
        total_chars <= 200,
        "shared context-budget exceeded after rescue append: {total_chars}"
    );
    Ok(())
}

/// Checks that direct ASCII position extraction matches SQLite `unicode61`
/// boundaries across CRLF, accented Unicode fallback, and `U+2065..=U+2069`
/// non-separator code points, and populates `select_breakdown` under tracing.
#[test]
fn unicode61_ascii_fast_path_matches_sqlite_including_u2065_u2069() -> TestResult {
    let pad = "Routine dockside maintenance checklist entry. ".repeat(14);
    let log = format!(
        "user: We visited the café in Montréal on Friday.\r\n\
         assistant: Did you inspect the harbor?\r\n\
         user: {pad}Joined token tree\u{2066}house must not match separate tree.\r\n\
         assistant: Noted.\r\n\
         user: Separate tree and house near the espresso bar.\r\n\
         assistant: Glad to hear it.\r\n"
    );
    let hits = passages(
        &log,
        &["tree house", "--focused", "--any", "--turn-budget", "240"],
    )?;
    let joined = texts(&hits).join("\n");
    assert!(
        joined.contains("Separate tree and house"),
        "expected genuine separated tokens to match: {joined}"
    );
    assert!(
        !joined.contains("tree\u{2066}house"),
        "U+2066 is not a unicode61 separator and must not match 'tree'/'house': {joined}"
    );

    let sandbox = wiki(&[("sessions/trip.md", &log)])?;
    let trace_path = sandbox.work().join("trace.jsonl");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_wiki"))
        .current_dir(sandbox.work())
        .env("WIKI_SEARCH_TRACE", &trace_path)
        .args([
            "search",
            "café espresso",
            "--json",
            "--unit",
            "passage",
            "--conversation",
            "--focused",
            "--any",
            "--turn-budget",
            "600",
        ])
        .output()?;
    assert!(output.status.success(), "wiki search failed: {output:?}");
    let trace_line = fs::read_to_string(&trace_path)?;
    let trace: Value = serde_json::from_str(trace_line.trim())?;
    let breakdown = &trace["timings_ms"]["select_breakdown"];
    assert!(
        breakdown.is_object(),
        "expected select_breakdown in trace timings: {trace}"
    );
    assert!(breakdown["positions_sql_ms"].as_f64().is_some());
    assert!(breakdown["positions_decode_ms"].as_f64().is_some());
    assert!(breakdown["line_map_ms"].as_f64().is_some());
    Ok(())
}
