//! The clock a command reads from WIKI_FREEZE_TIME.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;

use test_case::test_case;

use crate::support::CLOCK_WARNING;
use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::retrieval::document;
use crate::support::retrieval::paths;
use crate::support::tree::tree;

const ERROR: &str = "error: WIKI_FREEZE_TIME must be an RFC 3339 instant in UTC years \
    0001 to 9999, like 2026-01-02T03:04:05Z, got";

/// Checks that even a quiet update warns and stamps every file at the fixed UTC second.
#[test_case("\u{2028} 2000-03-01T00:02:03.999999+05:30\n", "2000-02-29T18:32:03Z"; "leap century")]
#[test_case("1969-12-31T23:59:59.999999Z", "1969-12-31T23:59:59Z"; "before the epoch")]
#[test_case("2024-02-29T00:00:00Z", "2024-02-29T00:00:00Z"; "leap day")]
#[test_case("0001-01-01T01:00:00+01:00", "0001-01-01T00:00:00Z"; "first UTC second")]
#[test_case("9999-12-31T22:59:59-01:00", "9999-12-31T23:59:59Z"; "last UTC second")]
fn an_offset_applies_before_the_utc_year_check(value: &str, expected: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(
        root.join("_index.md"),
        "---\nname: work\ndesc: Notes.\n---\n\n# work\n\n***\n",
    )?;
    fs::write(root.join("page.md"), "# Page\n")?;
    let mut command = sandbox.command(&["--quiet", "update"]);
    command.env("WIKI_FREEZE_TIME", value);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    assert!(output.stdout.is_empty(), "{output}");
    assert!(output.stderr.starts_with(CLOCK_WARNING), "{output}");
    assert!(!output.stderr.contains("Updated "), "{output}");
    let stamps = format!("\ncreated: {expected}\nupdated: {expected}\n");
    for path in ["page.md", "_index.md"] {
        let page = fs::read_to_string(root.join(path))?;
        assert!(page.contains(&stamps), "{path}: {page}");
    }
    Ok(())
}

/// Checks that a yearless stamp passes lint without inventing a revision date in search.
#[test_case("%m-%d", "02-29"; "leap day without a year")]
#[test_case("%H:%M", "09:00"; "clock without a date")]
fn yearless_stamps_are_display_only(format: &str, stamp: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(
        root.join(".wiki/settings.json"),
        format!(r#"{{"timestamp":{{"format":"{format}"}}}}"#),
    )?;
    fs::write(
        root.join("_index.md"),
        "---\nname: work\ndesc: Notes.\n---\n\n# work\n\n***\n\nA log of the trip.\n",
    )?;
    fs::write(
        root.join("log.md"),
        "---\ndesc: Travel.\n---\n\n# Log\n\nCobalt ferry.\n",
    )?;
    let mut update = sandbox.command(&["update"]);
    update.env("WIKI_FREEZE_TIME", "2024-02-29T09:00:00Z");
    let output = sandbox.observe(update)?;
    assert!(output.status.success(), "{output}");
    assert!(fs::read_to_string(root.join("log.md"))?.contains(stamp));
    let lint = sandbox.run(&["lint"])?;
    assert!(lint.status.success(), "{lint}");

    let data = document(
        &sandbox,
        &["search", "cobalt", "--unit", "passage", "--show-meta"],
    )?;
    assert_eq!(paths(&data), ["log.md"]);
    let meta = &data["results"][0]["meta"];
    assert!(meta.is_object());
    assert!(meta.get("created_at").is_none() && meta.get("updated_at").is_none());
    Ok(())
}

/// Checks that bad syntax, impossible dates and out-of-range UTC years prevent writes.
#[test]
fn a_bad_clock_leaves_the_wiki_untouched() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("page.md"), "Draft.\n")?;
    let before = tree(&sandbox.work())?;
    for value in [
        "2026-01-02 03:04:05Z",
        "2026-01-02t03:04:05Z",
        "2026-01-02T03:04:05z",
        "2026-01-02T03:04:60Z",
        "2026-01-02T24:00:00Z",
        "2026-01-02T03:04:05.1234567Z",
        "2026-01-02T03:04:05+05:60",
        "2026-01-02T03:04:05+0530",
        "2026-01-02T03:04:05",
        "２026-01-02T03:04:05Z",
        "2023-02-29T00:00:00Z",
        "1900-02-29T00:00:00Z",
        "2026-04-31T00:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026-00-10T00:00:00Z",
        "2026-01-00T00:00:00Z",
        "0000-12-31T23:59:59Z",
        "0001-01-01T00:00:00+00:01",
        "9999-12-31T23:59:59-00:01",
    ] {
        let mut command = sandbox.command(&["update"]);
        command.env("WIKI_FREEZE_TIME", value);
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(2), "{value}: {output}");
        assert!(output.stdout.is_empty(), "{value}: {output}");
        assert_eq!(output.stderr, format!("{ERROR} '{value}'.\n"), "{value}");
        assert_eq!(tree(&sandbox.work())?, before, "{value}");
    }
    Ok(())
}

/// Checks that the clock is validated before a command's own option checks.
#[test]
fn clock_errors_quote_the_original_environment_value() -> TestResult {
    let sandbox = Sandbox::new()?;
    for (value, shown) in [
        (OsStr::new(" it's \"q\" "), r#"' it\'s "q" '"#),
        (OsStr::from_bytes(b" \xff2026 "), r"' \udcff2026 '"),
    ] {
        let mut command = sandbox.command(&["update", "--path", ""]);
        command.env("WIKI_FREEZE_TIME", value);
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(2), "{output}");
        assert!(output.stdout.is_empty(), "{output}");
        assert_eq!(output.stderr, format!("{ERROR} {shown}.\n"));
    }
    Ok(())
}

/// Checks that a clockless public command still validates the setting and ignores blanks.
#[test]
fn completion_warns_only_for_a_set_clock() -> TestResult {
    let sandbox = Sandbox::new()?;
    for (value, code, stderr) in [
        (" \u{a0}\n", 0, ""),
        ("2026-01-02T03:04:05Z", 0, CLOCK_WARNING),
        ("now", 2, &format!("{ERROR} 'now'.\n")),
    ] {
        let mut command = sandbox.command(&["completion", "bash"]);
        command.env("WIKI_FREEZE_TIME", value);
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(code), "{output}");
        assert_eq!(output.stderr, stderr, "{value}");
        assert_eq!(output.stdout.is_empty(), code == 2, "{value}");
    }
    Ok(())
}
