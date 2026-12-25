//! The line-oriented interface to the optional comparison probe.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Seek as _;
use std::io::Write as _;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;

mod commands;
mod filesystem;

/// Checks that the catalog lists each name once without consulting the clock.
#[test]
fn the_catalog_names_each_entry_once() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["_probe", "--list"]);
    command.env("WIKI_FREEZE_TIME", "now");
    let run = sandbox.observe(command)?;
    assert!(run.status.success(), "{run}");
    assert_eq!(run.stderr, "");
    assert!(run.stdout.ends_with('\n'));
    let mut names = BTreeSet::new();
    for line in run.stdout.lines() {
        let entry: Value = serde_json::from_str(line)?;
        let name = entry["name"].as_str().expect("an entry has a name");
        assert!(names.insert(name.to_owned()), "duplicate {name}");
        assert!(
            entry["rust"].as_str().is_some_and(|s| !s.is_empty()),
            "{entry}"
        );
        if name == "ESCAPED_CHARS" {
            assert_eq!(entry["operations"], json!(["search", "finditer"]));
            assert!(entry["pattern"].is_string());
            assert!(entry["flags"].is_string());
        }
    }
    for name in [
        "ESCAPED_CHARS",
        "GLOB_STAR_RUN",
        "INTEGER",
        "parse_page",
        "nfc",
        "walk",
        "apply_plan",
    ] {
        assert!(names.contains(name), "missing {name}");
    }
    Ok(())
}

/// Checks that a bad line consumes exactly one reply, even for invalid bytes
/// or a final request without a newline.
#[test]
fn malformed_requests_do_not_shift_later_replies() -> TestResult {
    let malformed: &[&[u8]] = &[
        b"\xff",
        b"",
        b"[]",
        br#"{"name":"missing","args":{}}"#,
        br#"{"name":"nfc","args":{}}"#,
        br#"{"name":"nfc","args":{"text":1}}"#,
        br#"{"name":"nfc","args":{"text":"a","form":"NFD"}}"#,
        br#"{"name":"notice","args":{"kind":"page_adopt","fields":{}}}"#,
    ];
    let mut input = tempfile::tempfile()?;
    for line in malformed {
        input.write_all(line)?;
        writeln!(input)?;
    }
    input.write_all(br#"{"name":"nfc","args":{"text":"e\u0301"}}"#)?;
    let output = run(&Sandbox::new()?, input)?;
    let mut replies = output.lines().map(serde_json::from_str::<Value>);
    for _ in malformed {
        let reply = replies.next().expect("a reply for each bad line")?;
        assert!(reply["invalid"].is_string(), "{reply}");
    }
    assert_eq!(replies.next().transpose()?, Some(json!({"returned": "é"})));
    assert!(replies.next().is_none());
    Ok(())
}

/// Checks that large integers pass through the wire without floating-point rounding.
#[test]
fn the_wire_keeps_every_digit_of_an_integer() -> TestResult {
    let digits = "123456789012345678901234567890";
    let mut input = tempfile::tempfile()?;
    let request = json!({"name": "strict_loads", "args": {"text": digits}});
    writeln!(input, "{request}")?;
    assert_eq!(
        run(&Sandbox::new()?, input)?,
        format!("{{\"returned\":{digits}}}\n")
    );
    Ok(())
}

/// Checks that the same digit limit reaches callers through each grammar.
#[test]
fn integers_beyond_the_python_limit_report_value_errors() -> TestResult {
    let digits = "1".repeat(4_300 + 1);
    let repeat = format!("a{{{digits}}}");
    let group = format!(r"\g<{digits}>");
    let requests = [
        json!({"name": "bounded_loads", "args": {"text": digits}}),
        json!({"name": "json_repr", "args": {"text": digits}}),
        json!({"name": "re_search", "args": {"pattern": repeat, "flags": "", "text": "a"}}),
        json!({"name": "re_sub", "args": {
            "pattern": "a", "flags": "", "text": "a", "repl": group
        }}),
    ];
    let text = "Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits; \
        use sys.set_int_max_str_digits() to increase the limit";
    for (request, reply) in requests.iter().zip(answers(&Sandbox::new()?, &requests)?) {
        assert_eq!(
            reply,
            json!({"raised": "ValueError", "text": text}),
            "{}",
            request["name"]
        );
    }
    Ok(())
}

/// Checks the wire representation of values, exceptions and refusals.
/// Each line pairs a function and its arguments with the expected reply.
#[test_case(include_str!("../fixtures/probe/format.jsonl"); "format")]
#[test_case(include_str!("../fixtures/probe/text.jsonl"); "text")]
fn protocol_examples(examples: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut requests = Vec::new();
    let mut expected = Vec::new();
    for line in examples.lines() {
        let (name, args, reply): (&str, Value, Value) = serde_json::from_str(line)?;
        requests.push(json!({"name": name, "args": args}));
        expected.push(reply);
    }
    let replies = answers(&sandbox, &requests)?;
    for (line, (actual, expected)) in replies.iter().zip(expected).enumerate() {
        assert_eq!(*actual, expected, "line {}: {}", line + 1, requests[line]);
    }
    Ok(())
}

/// Checks that each notice carries its kind, human text and reporting level.
#[test]
fn notices_preserve_structured_and_printable_forms() -> TestResult {
    let mut requests = Vec::new();
    let mut levels = Vec::new();
    for line in include_str!("../fixtures/probe/notice.jsonl").lines() {
        let (kind, items, level): (&str, Value, &str) = serde_json::from_str(line)?;
        requests
            .push(json!({"name":"notice","args":{"kind":kind,"fields":{"~":"map","items":items}}}));
        levels.push(level);
    }
    let replies = answers(&Sandbox::new()?, &requests)?;
    for ((request, reply), level) in requests.iter().zip(replies).zip(levels) {
        let kind = &request["args"]["kind"];
        let tuple = &reply["returned"];
        assert_eq!(tuple["~"], "tuple", "{kind}: {reply}");
        let items = &tuple["items"];
        assert_eq!(items[2], level, "{kind}");
        let fields = items[1]["items"].as_array().expect("ordered fields");
        assert!(fields.contains(&json!(["kind", kind])), "{reply}");
        assert!(fields.contains(&json!(["text", items[0]])), "{reply}");
    }
    Ok(())
}

/// Checks that a malformed notice fails at the argument that broke its schema.
#[test]
fn notices_require_fields_of_the_right_type() -> TestResult {
    let cases = [
        ("unknown", json!([]), "kind"),
        ("restamp", json!([["path", 1]]), "path"),
        (
            "page_adopt",
            json!([["path", "p"], ["title", true]]),
            "title",
        ),
        (
            "desc_long",
            json!([["path", "p"], ["length", -1]]),
            "length",
        ),
        ("restamp", json!([["path", "p"], ["extra", 1]]), "fields"),
    ];
    let requests: Vec<_> = cases.iter().map(|(kind, items, _)| {
        json!({"name": "notice", "args": {"kind": kind, "fields": {"~": "map", "items": items}}})
    }).collect();
    for ((kind, _, key), reply) in cases.iter().zip(answers(&Sandbox::new()?, &requests)?) {
        let error = reply["invalid"].as_str().expect("invalid notice");
        assert!(error.contains(key), "{kind}: {error}");
    }
    Ok(())
}

/// Returns a reply for each request so a test can name them in order.
fn batch<const N: usize>(sandbox: &Sandbox, requests: &[Value; N]) -> TestResult<[Value; N]> {
    Ok(answers(sandbox, requests)?
        .try_into()
        .expect("one reply per request"))
}

/// Sends a batch in one process and verifies the one-to-one framing.
fn answers(sandbox: &Sandbox, requests: &[Value]) -> TestResult<Vec<Value>> {
    let mut input = tempfile::tempfile()?;
    for request in requests {
        writeln!(input, "{request}")?;
    }
    let replies = run(sandbox, input)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(replies.len(), requests.len(), "{replies:?}");
    Ok(replies)
}

/// Feeds the probe without adding the request file to the wiki it inspects.
fn run(sandbox: &Sandbox, mut input: File) -> TestResult<String> {
    input.rewind()?;
    let mut command = sandbox.command(&["_probe"]);
    command
        .env("TZDIR", sandbox.work().join("zones"))
        .stdin(input);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stderr, "");
    assert!(output.stdout.ends_with('\n'));
    Ok(output.stdout)
}
