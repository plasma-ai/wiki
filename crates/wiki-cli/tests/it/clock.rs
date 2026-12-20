//! Tests for `WIKI_FREEZE_TIME`, the switch that fixes the clock: which values
//! a command takes, and which runs read it.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;

use crate::support::Sandbox;
use crate::support::TestResult;

/// The line a public command opens stderr with while the switch is set.
const NOTICE: &str =
    "warning: WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.\n";

/// The values v1 takes: an RFC 3339 instant with a capital `T` and `Z`, up to
/// six digits of a second, white space around it, on a date of the calendar,
/// in the UTC years 1001 to 9998.
const TAKEN: &[&str] = &[
    "2026-01-02T03:04:05Z",
    "  2026-01-02T03:04:05Z\n",
    "\u{2028}2026-01-02T03:04:05Z",
    "2026-01-02T03:04:05.123456+05:30",
    "2024-02-29T00:00:00Z",
    "2000-02-29T00:00:00Z",
    "1001-01-01T00:00:00Z",
    "1001-01-01T05:00:00+05:00",
    "9998-12-31T23:59:59.999999Z",
    "9998-12-31T18:59:59-05:00",
];

/// The values v1 refuses, each with its `repr` as the message names it.
const REFUSED: &[(&str, &str)] = &[
    ("now", "'now'"),
    ("2026-01-02 03:04:05Z", "'2026-01-02 03:04:05Z'"),
    ("2026-01-02t03:04:05z", "'2026-01-02t03:04:05z'"),
    ("2026-01-02T03:04:60Z", "'2026-01-02T03:04:60Z'"),
    ("2026-01-02T24:00:00Z", "'2026-01-02T24:00:00Z'"),
    (
        "2026-01-02T03:04:05.1234567Z",
        "'2026-01-02T03:04:05.1234567Z'",
    ),
    ("2026-01-02T03:04:05+05:60", "'2026-01-02T03:04:05+05:60'"),
    ("2026-01-02T03:04:05", "'2026-01-02T03:04:05'"),
    (
        "\u{FF12}026-01-02T03:04:05Z",
        "'\u{FF12}026-01-02T03:04:05Z'",
    ),
    ("2023-02-29T00:00:00Z", "'2023-02-29T00:00:00Z'"),
    ("1900-02-29T00:00:00Z", "'1900-02-29T00:00:00Z'"),
    ("2026-04-31T00:00:00Z", "'2026-04-31T00:00:00Z'"),
    ("2026-13-01T00:00:00Z", "'2026-13-01T00:00:00Z'"),
    ("2026-00-10T00:00:00Z", "'2026-00-10T00:00:00Z'"),
    ("2026-01-00T00:00:00Z", "'2026-01-00T00:00:00Z'"),
    ("0000-01-01T00:00:00Z", "'0000-01-01T00:00:00Z'"),
    ("0001-01-01T00:00:00+05:00", "'0001-01-01T00:00:00+05:00'"),
    ("1000-12-31T23:59:59Z", "'1000-12-31T23:59:59Z'"),
    ("1001-01-01T00:00:00+00:01", "'1001-01-01T00:00:00+00:01'"),
    ("9999-01-01T00:00:00Z", "'9999-01-01T00:00:00Z'"),
    ("9998-12-31T23:59:59-00:01", "'9998-12-31T23:59:59-00:01'"),
    (" it's \"q\" ", r#"'it\'s "q"'"#),
];

/// Checks that a command run under a value v1 takes opens stderr with the
/// notice and goes on, and that one run under a value v1 refuses does nothing
/// but report it, in v1's words, and exit 2.
#[test]
fn a_command_takes_the_instants_v1_takes() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut wrong = Vec::new();
    for value in TAKEN {
        let output = run_public(&sandbox, OsStr::new(value))?;
        if (output.status.code(), output.stderr.as_str()) != (Some(0), NOTICE) {
            wrong.push(format!("{value:?}: {output}"));
        }
    }
    for (value, repr) in REFUSED {
        let output = run_public(&sandbox, OsStr::new(value))?;
        let expected = refusal(repr);
        if (output.status.code(), output.to_string()) != (Some(2), expected) {
            wrong.push(format!("{value:?}: {output}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// Checks that a value of white space alone leaves the clock running, and
/// that a value that is no UTF-8 is named as Python decodes it.
#[test]
fn a_blank_value_is_unset_and_an_undecoded_one_is_refused() -> TestResult {
    let sandbox = Sandbox::new()?;
    let output = run_public(&sandbox, OsStr::new(" \u{A0}\n"))?;
    assert_eq!(
        (output.status.code(), output.stderr.as_str()),
        (Some(0), ""),
        "{output}"
    );
    let output = run_public(&sandbox, OsStr::from_bytes(b" \xff2026 "))?;
    assert_eq!(output.to_string(), refusal(r"'\udcff2026'"));
    Ok(())
}

/// Checks that what the parser answers itself, help, the version and a usage
/// error, reads no clock, and neither does a private command.
#[test]
fn only_a_public_command_reads_the_clock() -> TestResult {
    let sandbox = Sandbox::new()?;
    let cases = [
        (&["--version"][..], 0),
        (&["--help"], 0),
        (&["install", "--help"], 0),
        (&["install", "--no-such-option"], 2),
        (&["_merge", "base", "ours", "theirs", "7", "page.md"], 255),
        #[cfg(feature = "probe")]
        (&["_probe", "--list"], 0),
    ];
    for (args, code) in cases {
        let mut command = sandbox.command(args);
        command.env("WIKI_FREEZE_TIME", "now");
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output}");
        assert!(
            !output.stderr.contains("WIKI_FREEZE_TIME"),
            "{args:?}: {output}"
        );
    }
    Ok(())
}

/// Runs `completion bash`, a public command that writes nothing to stderr
/// of its own, with `WIKI_FREEZE_TIME` set to `value`.
fn run_public(sandbox: &Sandbox, value: &OsStr) -> TestResult<crate::support::RunOutput> {
    let mut command = sandbox.command(&["completion", "bash"]);
    command.env("WIKI_FREEZE_TIME", value);
    sandbox.observe(command)
}

/// Returns what a run shows that refuses the value whose `repr` is `repr`.
fn refusal(repr: &str) -> String {
    format!(
        "------- stderr -------\nerror: WIKI_FREEZE_TIME must be an RFC 3339 instant in the UTC years 1001 to 9998, like 2026-01-02T03:04:05Z, got {repr}.\n[exit status: 2]\n"
    )
}
