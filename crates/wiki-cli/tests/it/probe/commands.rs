//! Tests for the probe's settings, planning, write and lint answers.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use serde_json::Value;
use serde_json::json;

use super::answers;
use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::tree::tree;

/// Checks the reason for a failure without fixing the whole diagnostic.
#[track_caller]
fn assert_message(reply: &Value, field: &str, reason: &str) {
    assert!(
        reply[field]
            .as_str()
            .is_some_and(|text| text.contains(reason)),
        "expected {field} to contain {reason:?} in {reply}"
    );
}

/// Checks that file bytes yield a warning, ordered policies and one verdict per name.
#[test]
fn settings_and_name_checks_share_the_supplied_file() -> TestResult {
    let sandbox = Sandbox::new()?;
    let data = serde_json::to_vec(&json!({
        "naming": {"validate": ["identifier"], "pattern": "[a-z]+"}, "map": {"desc_limit": 3},
        "lint": {"strict": true}, "exclude": {"patterns": ["drafts/"]},
        "links": {"external": ["../guide", "../guide/"]}, "x": 1
    }))?;
    let requests = [
        json!({"name": "settings", "args": {"data": data}}),
        json!({"name": "name_violation", "args": {"data": data, "names": ["ok", "a-b", "A"]}}),
        json!({"name": "settings", "args": {"data": b"\xef\xbb\xbf{}"}}),
        json!({"name": "settings", "args": {
            "data": r#"{"naming":{"pattern":"\\N{LATIN SMALL LETTER A}"}}"#.as_bytes()
        }}),
        json!({"name": "name_violation", "args": {"data": br#"{"naming":1}"#, "names": ["ok"]}}),
    ];
    let replies = answers(&sandbox, &requests)?;
    let warnings = [["x", "unknown key 'x' (ignored)"]];
    let denied = ["#", "*", "/", "[", "\\", "]", "|"];
    let rules = ["identifier"];
    let naming = json!([rules, [], denied, "[a-z]+", 1, null, true, ["_index"]]);
    let timestamp = json!(["%Y-%m-%dT%H:%M:%SZ", null]);
    let map = json!([3, "  ", "..."]);
    let links = [["../guide", "[ROOT]/tmp/guide"]];
    assert_eq!(
        replies[0],
        json!({"returned": [warnings, naming, timestamp, map, false, true, ["drafts/"], links]})
    );
    assert_eq!(
        replies[1],
        json!({"returned": [null, "fails the 'identifier' rule", "does not match the required pattern"]})
    );
    assert_eq!(replies[2]["raised"], "ValueError");
    assert_message(&replies[2], "text", "byte-order mark");
    assert_message(&replies[3], "refused", "naming.pattern");
    assert_eq!(replies[4]["raised"], "ValueError");
    assert_message(&replies[4], "text", "naming block");
    Ok(())
}

/// Checks that the regex verdict gives the same hint lines as `match`, in order.
#[test]
fn regex_verdict_reports_the_hints_printed_by_match() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("page.md"), "[a\n")?;
    let pattern = "[[][a&&b]";
    let output = sandbox.run(&["match", pattern])?;
    assert!(output.status.success(), "{output}");
    let hints: Vec<_> = output
        .stderr
        .lines()
        .map(|line| line.strip_prefix("hint: ").expect("a hint line"))
        .collect();
    assert_eq!(hints.len(), 2, "{output}");
    let request = json!({"name": "regex_verdict", "args": {
        "pattern": pattern, "flags": "", "texts": ["[a"]
    }});
    let replies = answers(&sandbox, &[request])?;
    assert_eq!(replies[0]["returned"][0], json!(hints));
    Ok(())
}

/// Checks that code point spans distinguish empty captures from absent ones.
#[test]
fn pattern_replies_preserve_the_operation_and_capture_spans() -> TestResult {
    let pattern = |name: &str, text: &str| json!({"name": name, "args": {"text": text}});
    let requests = [
        pattern("TIMESTAMP_DIRECTIVE", "é%:z%"),
        pattern("TIMESTAMP_TOKEN", "é%:z%"),
        pattern("CONFLICT_MARKER", "<<<<<<< ours"),
        pattern("WIKILINK", "[[é]] [[x|]]"),
    ];
    let replies = answers(&Sandbox::new()?, &requests)?;
    let expected = [
        json!({"finditer": [[[[1, 4]], []], [[[4, 5]], []]]}),
        json!({"finditer": [[[[0, 1]], []], [[[1, 4]], []]]}),
        json!({"match": [[[0, 8], [0, 7], [7, 8]], []]}),
        json!({"finditer": [[[[0, 3], [2, 3], null], []], [[[6, 10], [8, 9], [10, 10]], []]]}),
    ];
    for ((request, reply), expected) in requests.iter().zip(replies).zip(expected) {
        assert_eq!(reply["returned"], expected, "{request}");
    }
    Ok(())
}

/// Checks that a page plan returns the formatted clock and the fields its index reads.
#[test]
fn a_page_plan_reports_each_field_separately() -> TestResult {
    let sandbox = Sandbox::new()?;
    let page = |text: &str, instant: i64, required: bool| {
        json!({"name": "plan_page", "args": {
            "text": text, "path": "notes/start.md", "titles_required": required,
            "instant": instant, "format": "%d.%m.%Y %H:%M %z", "zone": null
        }})
    };
    let text = "---\ndesc: Start here.\ncategory: guides\n---\n";
    let requests = [
        page(text, 1_767_323_045, true),
        page("---\nname: x\n\u{feff}---\ndesc: Outside.\n---\n", 0, false),
        page(text, 253_402_300_800, true),
    ];
    let replies = answers(&sandbox, &requests)?;
    let stamp = "02.01.2026 03:04 +0000";
    let planned = format!(
        "---\nname: notes/start\ntitle: null\ndesc: Start here.\ncategory: guides\ncreated: {stamp}\nupdated: {stamp}\n---\n"
    );
    let fields = [
        ["returned", "guides"],
        ["returned", "Start here."],
        ["returned", "Start here."],
    ];
    assert_eq!(replies[0]["returned"], json!([stamp, planned, [], fields]));

    // Repair exposes a closing fence. The description is now in the body.
    let repaired = &replies[1]["returned"];
    let text = repaired[1].as_str().unwrap();
    assert!(text.contains("\n---\ndesc: Outside.\n"), "{text}");
    assert_eq!(
        repaired[3],
        json!([["returned", ""], ["returned", null], ["returned", null]])
    );
    assert_message(&replies[2], "invalid", "instant");
    Ok(())
}

/// Checks that a scoped plan lists unchanged files as null and leaves other pages unread.
#[test]
fn only_the_full_plan_reports_a_decode_error_outside_the_scope() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work().join("book");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}")?;
    fs::create_dir(root.join("notes"))?;
    fs::write(root.join("outside.md"), b"ok\n\xff")?;
    fs::write(
        root.join("notes/start.md"),
        "---\nname: notes/start\ndesc: Start.\ncreated: c\nupdated: u\n---\n",
    )?;
    fs::write(
        root.join("notes/_index.md"),
        "---\n\u{feff}\u{feff}\u{feff}\nname: n\n---\n",
    )?;
    let before = tree(&root)?;
    let plan =
        |scope: &str| json!({"name": "plan", "args": {"root": root, "scope": scope, "instant": 0}});
    let replies = answers(&sandbox, &[plan("notes"), plan("")])?;
    let stamp = "1970-01-01T00:00:00Z";
    let index = format!(
        "---\nname: notes\ndesc: ...\ncreated: {stamp}\nupdated: {stamp}\n---\n\n# notes\n\n[[_index|..]]\n\n[[notes/start|start]]: Start.\n\n***\n"
    );
    let files = json!([["notes/start.md", null], ["notes/_index.md", index]]);
    let notices = [[
        "link_add",
        "New link: [[notes/start|start]] in notes/_index.md",
    ]];
    assert_eq!(replies[0]["returned"], json!([stamp, files, notices, []]));
    assert_eq!(replies[1]["raised"], "PageDecodeError");
    assert_message(&replies[1], "text", "outside.md: not valid UTF-8 at byte 3");
    assert_eq!(tree(&root)?, before);
    Ok(())
}

/// Checks that bad arguments and failed directory reads keep their own error kinds.
#[test]
fn a_plan_distinguishes_invalid_arguments_from_exceptions() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let requests = [
        json!({"name": "plan", "args": {"root": "bad\0root", "scope": "", "instant": 0}}),
        json!({"name": "plan", "args": {"root": ".", "scope": "", "instant": 253_402_300_800_i64}}),
        json!({"name": "plan", "args": {"root": ".", "scope": "_index.md", "instant": 0}}),
    ];
    let replies = answers(&sandbox, &requests)?;
    assert_message(&replies[0], "invalid", "embedded null");
    assert_message(&replies[1], "invalid", "instant");
    assert_eq!(replies[2]["raised"], "NotADirectoryError");
    Ok(())
}

/// Checks that a write reports the resulting file and a skipped deletion reports its absence.
#[test]
fn apply_reports_the_file_mode_and_any_leftover_files() -> TestResult {
    let sandbox = Sandbox::new()?;
    // New files take the process's umask.
    let new = fs::File::create(sandbox.work().join("new"))?;
    let mode = new.metadata()?.permissions().mode() & 0o777;
    let planned = "---\nupdated: old\n---\n";
    let apply = |baseline: Option<&str>, disk: Option<&str>| {
        json!({"name": "apply_plan", "args": {
            "baseline": baseline, "planned": planned, "disk": disk, "now": "2026-01-02"
        }})
    };
    let requests = [
        apply(None, None),
        apply(Some("earlier"), None),
        apply(Some("earlier"), Some("changed")),
    ];
    let replies = answers(&sandbox, &requests)?;
    let skip = [[
        "write_skip",
        "Skipping page.md: changed during update; re-run `wiki update`",
    ]];
    assert_eq!(
        replies[0]["returned"],
        json!(["---\nupdated: 2026-01-02\n---\n", true, [], mode, 0])
    );
    assert_eq!(replies[1]["returned"], json!([null, false, skip, null, 0]));
    assert_eq!(
        replies[2]["returned"],
        json!(["changed", false, skip, mode, 0])
    );
    Ok(())
}

/// Checks that both offset and instant use microseconds and only UTC shares the default zone.
#[test]
fn stamp_instants_distinguish_fixed_offsets_from_the_policy_zone() -> TestResult {
    let sandbox = Sandbox::new()?;
    let zones = sandbox.work().join("zones");
    fs::create_dir(&zones)?;
    fs::write(zones.join("Broken"), "no zone")?;
    let instant = |stamp: &str, zone: Option<&str>| {
        json!({"name": "stamp_instant", "args": {
            "stamp": stamp, "format": "%Y-%m-%dT%H:%M:%S%z", "zone": zone
        }})
    };
    let epoch = "1970-01-01T00:00:00+0000";
    let requests = [
        instant("1970-01-01T00:00:00+0530", None),
        instant(epoch, None),
        instant(epoch, Some("Missing")),
        instant(epoch, Some("Broken")),
        instant(epoch, Some("../Broken")),
        json!({"name": "stamp_instant", "args": {"stamp": epoch, "format": "%Q", "zone": null}}),
        instant("yesterday", None),
    ];
    let replies = answers(&sandbox, &requests)?;
    let midnight = [1970, 1, 1, 0, 0, 0];
    assert_eq!(
        replies[0]["returned"],
        json!([midnight, 19_800_000_000_i64, -19_800_000_000_i64, false])
    );
    assert_eq!(replies[1]["returned"], json!([midnight, 0, 0, true]));
    assert_message(&replies[2], "refused", "Missing");
    assert_eq!(
        replies[3],
        json!({"raised": "ValueError", "text": "it holds no TZif data"})
    );
    assert_eq!(replies[4], json!({"returned": null}));
    assert_message(&replies[5], "invalid", "format");
    assert_eq!(replies[6], json!({"returned": null}));
    Ok(())
}

/// Checks that a page plan and a stamp read share the supplied zone and its offset.
#[test]
fn a_page_plan_reports_its_local_clock_and_adoption_notice() -> TestResult {
    let sandbox = Sandbox::new()?;
    let zones = sandbox.work().join("zones");
    fs::create_dir(&zones)?;
    fs::write(zones.join("East"), crate::support::east_zone())?;
    let format = "%Y-%m-%d %H:%M";
    let page = |zone: &str| {
        json!({"name": "plan_page", "args": {
            "text": "Bare.", "path": "p.md", "instant": 0, "titles_required": false,
            "format": format, "zone": zone
        }})
    };
    let stamp = "1970-01-01 05:45";
    let requests = [
        page("East"),
        json!({"name": "stamp_instant", "args": {"stamp": stamp, "format": format, "zone": "East"}}),
        page("Missing"),
    ];
    let replies = answers(&sandbox, &requests)?;
    let planned = &replies[0]["returned"];
    assert_eq!(planned[0], stamp);
    assert_eq!(
        planned[2],
        json!([["page_adopt", "Adopted bare page: p.md (frontmatter added)"]])
    );
    assert_eq!(
        replies[1]["returned"],
        json!([[1970, 1, 1, 5, 45, 0], 20_700_000_000_i64, 0, true])
    );
    assert_message(&replies[2], "refused", "Missing");
    Ok(())
}

/// Checks that settling stamps returns both texts in order, with their own prose.
#[test]
fn a_merge_reads_the_stamp_after_byte_order_marks() -> TestResult {
    let sandbox = Sandbox::new()?;
    let ours = "---\n\u{feff}\u{feff}\u{feff}\nupdated: 2026-01-01\n---\nOurs.";
    let theirs = "---\nupdated: 2026-01-02\n---\nTheirs.";
    let requests = [
        json!({"name": "updated_stamp", "args": {"text": ours}}),
        json!({"name": "settle_stamps", "args": {
            "base": "", "ours": ours, "theirs": theirs, "format": "%Y-%m-%d", "zone": null
        }}),
    ];
    let replies = answers(&sandbox, &requests)?;
    assert_eq!(replies[0]["returned"], "2026-01-01");
    assert_eq!(
        replies[1]["returned"],
        json!([
            "---\n\u{feff}\u{feff}\u{feff}\nupdated: 2026-01-02\n---\nOurs.",
            theirs
        ])
    );
    Ok(())
}

/// Checks that a write before the epoch accepts signed seconds and validates the fraction.
#[test]
fn a_write_time_has_signed_seconds_and_unsigned_nanoseconds() -> TestResult {
    let sandbox = Sandbox::new()?;
    let write = |seconds: i64, nanos: i64, zone: Option<&str>| {
        json!({"name": "last_write_stamped", "args": {
            "stamp": "1969-12-31T23:59:00", "format": "%Y-%m-%dT%H:%M:%S", "zone": zone,
            "seconds": seconds, "nanoseconds": nanos
        }})
    };
    let requests = [
        write(-2, 500_000_000, None),
        write(0, 0, None),
        write(0, 0, Some("Missing")),
        write(0, 1_000_000_000, None),
    ];
    let replies = answers(&sandbox, &requests)?;
    assert_eq!(replies[0]["returned"], true);
    assert_eq!(replies[1]["returned"], false);
    assert_message(&replies[2], "refused", "Missing");
    assert_message(&replies[3], "invalid", "nanoseconds");
    Ok(())
}

/// Checks that marker and hint scans return line numbers even for a suppressed example.
#[test]
fn raw_marker_lines_survive_conflict_suppression() -> TestResult {
    let sandbox = Sandbox::new()?;
    let text = concat!(
        "<!-- delete this line when resolving -->\n",
        "<!-- start: no-lint -->\n<<<<<<< HEAD\n=======\n>>>>>>> branch\n<!-- end: no-lint -->\n"
    );
    let scan = |name: &str| json!({"name": name, "args": {"text": text}});
    let replies = answers(
        &sandbox,
        &[
            scan("conflict_marker_lines"),
            scan("merge_hint_lines"),
            scan("conflicted"),
        ],
    )?;
    assert_eq!(replies[0]["returned"], json!([3, 5]));
    assert_eq!(replies[1]["returned"], json!([1]));
    assert_eq!(replies[2]["returned"], false);
    Ok(())
}

/// Checks that the file probe returns ordered mappings for both issues and notes.
#[test]
fn an_index_reports_the_planned_diff_before_a_faulty_row() -> TestResult {
    let sandbox = Sandbox::new()?;
    let text =
        "---\nname: b\ndesc: ...\n---\n\n# B\n\n[[_index|..]]: Up\n\n[[c|child]]: No period\n\n***";
    let lint = |path: &str, text: &str, planned: &str, format: &str| {
        json!({"name": "lint_file", "args": {
            "path": path, "text": text, "planned": planned, "refusal": null,
            "format": format, "titles_required": false
        }})
    };
    let row = "[[c|child]]: No period";
    let requests = [
        lint("b/_index.md", text, &format!("{text}\n"), "%Y-%m-%d"),
        lint("b/page.md", row, row, "%Y-%m-%d"),
        lint("b/page.md", row, row, "%Q"),
    ];
    let replies = answers(&sandbox, &requests)?;
    let diff = json!({"~": "map", "items": [
        ["severity", "issue"], ["kind", "requires_update"], ["path", "b/_index.md"],
        ["text", "b/_index.md: Requires update (final newline differs)"]
    ]});
    let row = json!({"~": "map", "items": [
        ["severity", "issue"], ["kind", "missing_period"], ["path", "b/_index.md"],
        ["target", "c"], ["label", "child"], ["text", "b/_index.md: Missing period in [[c|child]]"]
    ]});
    let note = json!({"~": "map", "items": [
        ["severity", "note"], ["kind", "desc_missing"], ["path", "b/_index.md"],
        ["text", "b/_index.md: Needs desc"]
    ]});
    assert_eq!(replies[0]["returned"], json!([[diff, row], [note]]));
    assert_eq!(replies[1]["returned"], json!([[], []]));
    assert_message(&replies[2], "invalid", "format");
    Ok(())
}

/// Checks that null selects the index prose on disk and supplied text replaces it.
#[test]
fn link_checks_accept_an_override_and_a_strictness_flag() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(
        root.join("_index.md"),
        "# Book\n\n[[row|row]]: Row.\n\n***\n\n[[gone]]\n",
    )?;
    fs::write(
        root.join("page.md"),
        "---\ndesc: '[[not-prose]]'\n---\n[[_index]]\n",
    )?;
    let links = |path: &str, content: Option<&str>, strict: bool| {
        json!({"name": "lint_stale_links", "args": {
            "root": root, "path": path, "content": content, "strict": strict
        }})
    };
    let requests = [
        links("_index.md", None, false),
        links("_index.md", Some("[[draft|Next]]"), true),
        links("page.md", None, true),
    ];
    let replies = answers(&sandbox, &requests)?;
    let note = json!({"~": "map", "items": [
        ["severity", "note"], ["kind", "link_stale"], ["path", "_index.md"],
        ["target", "gone"], ["text", "_index.md: Stale link [[gone]]"]
    ]});
    let issue = json!({"~": "map", "items": [
        ["severity", "issue"], ["kind", "link_stale"], ["path", "_index.md"],
        ["target", "draft|Next"], ["text", "_index.md: Stale link [[draft|Next]]"]
    ]});
    assert_eq!(replies[0]["returned"], json!([[], [note]]));
    assert_eq!(replies[1]["returned"], json!([[issue], []]));
    assert_eq!(replies[2]["returned"], json!([[], []]));
    Ok(())
}

/// Checks that settings errors give the affected wiki when reached through an external link.
#[test]
fn planning_and_link_checks_report_the_same_invalid_settings() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work();
    for folder in ["host/.wiki", "guest/.wiki"] {
        fs::create_dir_all(root.join(folder))?;
    }
    fs::write(
        root.join("host/.wiki/settings.json"),
        r#"{"links":{"external":["../guest"]}}"#,
    )?;
    fs::write(root.join("guest/.wiki/settings.json"), r#"{"exclude":1}"#)?;
    fs::write(root.join("guest/_index.md"), "")?;
    let links = |root: &str| {
        json!({"name": "lint_stale_links", "args": {
            "root": root, "path": "page.md", "content": "[[../guest]]", "strict": false
        }})
    };
    let requests = [
        json!({"name": "plan", "args": {"root": "guest", "scope": "", "instant": 0}}),
        links("guest"),
        links("host"),
    ];
    let replies = answers(&sandbox, &requests)?;
    let error = "The exclude block must be a JSON object in .wiki/settings.json.";
    assert_eq!(replies[0], json!({"raised": "ValueError", "text": error}));
    assert_eq!(replies[1], replies[0]);
    assert_eq!(replies[2]["raised"], "ValueError");
    assert_eq!(
        replies[2]["text"],
        format!("links.external wiki '../guest': {error}")
    );
    Ok(())
}
