//! Build identity recorded before argument parsing.

use std::fs;

use serde_json::Value;
use serde_json::json;

use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks that a usage failure appends its own identity after a successful invocation.
#[test]
fn a_trace_includes_runs_that_fail_to_parse() -> TestResult {
    let sandbox = Sandbox::new()?;
    let path = sandbox.home().join("trace");
    let expected = json!({
        "engine": "rust",
        "version": env!("CARGO_PKG_VERSION"),
        "build": env!("WIKI_BUILD_ID"),
    });
    for (argument, status, count) in [("--version", 0, 1), ("unknown", 2, 2)] {
        let mut command = sandbox.command(&[argument]);
        command.env("WIKI_TRACE", &path);
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(status), "{output}");

        let trace = fs::read_to_string(&path)?;
        assert!(trace.ends_with('\n'));
        assert_eq!(trace.lines().count(), count);
        for record in trace.lines() {
            assert_eq!(serde_json::from_str::<Value>(record)?, expected);
        }
    }
    Ok(())
}
