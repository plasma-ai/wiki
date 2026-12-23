//! Speaker attribution and the context kept around a search hit.

use std::fs;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;

/// Searches a single page and returns its passages in display order.
fn passages(source: &str, args: &[&str]) -> TestResult<Value> {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("log.md"), source)?;
    let mut command = sandbox.command(&["search", "--json"]);
    command.args(args);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    let mut document: Value = serde_json::from_str(&output.stdout)?;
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

/// Checks that a long answer keeps its speaker and the match near the end
/// of a single sentence. Even a tiny excerpt must end at a character boundary.
#[test_case(150, "Torx screwdriver"; "matched tool")]
#[test_case(5, "雪"; "first multibyte character")]
fn recalling_a_recommendation_clips_the_assistant_reply(cap: usize, expected: &str) -> TestResult {
    let chat = format!(
        "system: Keep replies brief.\nHuman: Which tool did you choose?\nAI:\n\
         {} I recommended the Torx screwdriver in 2023.\n",
        "雪".repeat(700)
    );
    let turns = passages(
        &chat,
        &[
            "Remind me which Torx screwdriver you recommended",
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

/// Checks that derived dates yield to the original exchange when the
/// byte limit only allows the passage itself.
#[test]
fn the_source_exchange_takes_priority_over_derived_dates() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let exchange = "user: I bought ferry tickets yesterday.\nassistant: Thanks!";
    fs::write(
        sandbox.work().join("log.md"),
        format!("## [2024-03-11] Booking\n{exchange}\n"),
    )?;
    let args = ["search", "ferry", "--conversation", "--json"];
    let plain = sandbox.run(&args)?;
    assert!(plain.status.success(), "{plain}");
    let budget = plain.stdout.len();
    let mut command = sandbox.command(&args);
    command.args(["--resolve-dates", "--max-bytes", &budget.to_string()]);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    assert!(output.stdout.len() <= budget);
    let document: Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(document["summary"]["truncated"], true);
    let hit = &document["results"][0]["passages"][0];
    assert!(hit.get("resolved_dates").is_none());
    assert_eq!(hit["text"], exchange);
    Ok(())
}
