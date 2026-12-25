//! The probe's conversions between requests, files and replies.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use serde_json::json;

use super::batch;
use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks that a byte array supplies both the ordered policies and the verdicts for each name.
#[test]
fn settings_and_name_checks_share_the_supplied_file() -> TestResult {
    let data = serde_json::to_vec(&json!({
        "naming": {"validate": ["identifier"], "pattern": "[a-z]+"}, "map": {"desc_limit": 3},
        "lint": {"strict": true}, "exclude": {"patterns": ["drafts/"]},
        "links": {"external": ["../guide"]}, "x": 1
    }))?;
    let unsupported = br#"{"naming":{"pattern":"a*+"}}"#;
    let malformed = br#"{"naming":1}"#;
    let requests = [
        json!({"name": "settings", "args": {"data": data}}),
        json!({"name": "name_violation", "args": {"data": data, "names": ["ok", "A"]}}),
        json!({"name": "settings", "args": {"data": unsupported}}),
        json!({"name": "name_violation", "args": {"data": malformed, "names": ["ok"]}}),
    ];
    let [settings, verdicts, refused, raised] = batch(&Sandbox::new()?, &requests)?;
    let warnings = [["x", "unknown key 'x' (ignored)"]];
    let denied = ["#", "*", "/", "[", "\\", "]", "|"];
    let rules = ["identifier"];
    let naming = json!([rules, [], denied, "[a-z]+", 1, null, true, ["_index"]]);
    let timestamp = json!(["%Y-%m-%dT%H:%M:%SZ", null]);
    let map = json!([3, "  ", "..."]);
    let links = [["../guide", "[ROOT]/tmp/guide"]];
    assert_eq!(
        settings,
        json!({"returned": [warnings, naming, timestamp, map, false, true, ["drafts/"], links]})
    );
    assert_eq!(
        verdicts,
        json!({"returned": [null, "does not match the required pattern"]})
    );
    let refusal = "naming.pattern of .wiki/settings.json is a regex this engine does not run: \
        unsupported construct: possessive quantifier";
    assert_eq!(refused, json!({"refused": refusal}));
    let error = "The naming block must be a JSON object in .wiki/settings.json.";
    assert_eq!(raised, json!({"raised": "ValueError", "text": error}));
    Ok(())
}

/// Checks that a fence exposed by repair leaves the description outside the reported fields.
#[test]
fn page_fields_come_from_the_repaired_block() -> TestResult {
    let request = json!({"name": "plan_page", "args": {
        "text": "---\nname: x\n\u{feff}---\ndesc: Outside.\n---\n", "path": "notes/start.md",
        "instant": 0, "format": "%Y-%m-%d", "zone": null, "titles_required": false
    }});
    let [reply] = batch(&Sandbox::new()?, &[request])?;
    let page = &reply["returned"];
    assert_eq!(page[0], "1970-01-01");
    let text = page[1].as_str().expect("planned text");
    assert!(text.contains("\n---\ndesc: Outside.\n"), "{text}");
    assert_eq!(
        page[3],
        json!([["returned", ""], ["returned", null], ["returned", null]])
    );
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
    let [created, deleted, edited] = batch(&sandbox, &requests)?;
    let skip = [[
        "write_skip",
        "Skipping page.md: changed during update; re-run `wiki update`",
    ]];
    assert_eq!(
        created["returned"],
        json!(["---\nupdated: 2026-01-02\n---\n", true, [], mode, 0])
    );
    assert_eq!(deleted["returned"], json!([null, false, skip, null, 0]));
    assert_eq!(edited["returned"], json!(["changed", false, skip, mode, 0]));
    Ok(())
}

/// Checks that offsets and instants use signed microseconds, with a flag for the policy zone.
#[test]
fn stamp_instants_distinguish_fixed_offsets_from_the_policy_zone() -> TestResult {
    let sandbox = Sandbox::new()?;
    let zones = sandbox.work().join("zones");
    fs::create_dir(&zones)?;
    fs::write(zones.join("East"), crate::support::east_zone())?;
    fs::write(zones.join("Broken"), "no zone")?;
    let instant = |stamp: &str, format: &str, zone: Option<&str>| {
        json!({"name": "stamp_instant", "args": {
            "stamp": stamp, "format": format, "zone": zone
        }})
    };
    let local = "%Y-%m-%d %H:%M";
    let fixed = "%Y-%m-%d %H:%M%z";
    let east = "1970-01-01 05:45";
    let requests = [
        instant("1970-01-01 00:00+0530", fixed, None),
        instant("1970-01-01 00:00+0000", fixed, None),
        instant(east, local, Some("East")),
        instant(east, local, Some("Missing")),
        instant(east, local, Some("Broken")),
        instant(east, local, Some("../Broken")),
    ];
    let [offset, utc, zoned, missing, broken, invalid] = batch(&sandbox, &requests)?;
    let midnight = [1970, 1, 1, 0, 0, 0];
    let micros = |hours: i64, minutes: i64| (hours * 60 + minutes) * 60 * 1_000_000;
    let offset_micros = micros(5, 30);
    assert_eq!(
        offset["returned"],
        json!([midnight, offset_micros, -offset_micros, false])
    );
    assert_eq!(utc["returned"], json!([midnight, 0, 0, true]));
    assert_eq!(
        zoned["returned"],
        json!([[1970, 1, 1, 5, 45, 0], micros(5, 45), 0, true])
    );
    assert_eq!(
        missing,
        json!({"refused": "no folder of the search path holds a zone file named \"Missing\""})
    );
    assert_eq!(
        broken,
        json!({"raised": "ValueError", "text": "it holds no TZif data"})
    );
    assert_eq!(invalid, json!({"returned": null}));
    Ok(())
}

/// Checks that a write before the epoch accepts signed seconds and validates the fraction.
#[test]
fn a_write_time_has_signed_seconds_and_unsigned_nanoseconds() -> TestResult {
    let write = |seconds: i64, nanos: i64| {
        json!({"name": "last_write_stamped", "args": {
            "stamp": "1969-12-31T23:59:00", "format": "%Y-%m-%dT%H:%M:%S", "zone": null,
            "seconds": seconds, "nanoseconds": nanos
        }})
    };
    let requests = [
        write(-2, 500_000_000),
        write(0, 0),
        write(0, -1),
        write(0, 1_000_000_000),
    ];
    let [before_epoch, epoch, negative, overflow] = batch(&Sandbox::new()?, &requests)?;
    assert_eq!(before_epoch["returned"], true);
    assert_eq!(epoch["returned"], false);
    for reply in [negative, overflow] {
        assert_eq!(
            reply["invalid"],
            "the argument for `nanoseconds` is not a count of nanoseconds below a second"
        );
    }
    Ok(())
}

/// Checks that lint issues and notes occupy separate lists of ordered mappings.
#[test]
fn lint_replies_preserve_field_order() -> TestResult {
    let text =
        "---\nname: b\ndesc: ...\n---\n\n# B\n\n[[_index|..]]: Up\n\n[[c|child]]: No period\n\n***";
    let request = json!({"name": "lint_file", "args": {
        "path": "b/_index.md", "text": text, "planned": text, "refusal": null,
        "format": "%Y-%m-%d", "titles_required": false
    }});
    let [reply] = batch(&Sandbox::new()?, &[request])?;
    let issue = json!({"~": "map", "items": [
        ["severity", "issue"], ["kind", "missing_period"], ["path", "b/_index.md"],
        ["target", "c"], ["label", "child"], ["text", "b/_index.md: Missing period in [[c|child]]"]
    ]});
    let note = json!({"~": "map", "items": [
        ["severity", "note"], ["kind", "desc_missing"], ["path", "b/_index.md"],
        ["text", "b/_index.md: Needs desc"]
    ]});
    assert_eq!(reply["returned"], json!([[issue], [note]]));
    Ok(())
}
