//! Stage records emitted by real reads and writes.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;

use serde_json::Value;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::spawned::Spawned;

/// Reads the JSON lines, checking that each reports a stage and a duration.
fn records(path: &Path) -> TestResult<Vec<Value>> {
    let text = fs::read_to_string(path)?;
    assert!(text.ends_with('\n'));
    let mut records = Vec::new();
    for line in text.lines() {
        let record: Value = serde_json::from_str(line)?;
        assert!(record["stage"].is_string(), "{line}");
        assert!(
            record["seconds"].as_f64().is_some_and(|time| time >= 0.0),
            "{line}"
        );
        records.push(record);
    }
    Ok(records)
}

/// Checks that successive reads append complete records, including the git calls inside the walk.
#[test]
fn each_run_appends_its_own_timings() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    fs::write(sandbox.work().join("page.md"), "Some words.\n")?;
    let path = sandbox.home().join("timings");
    let mut previous = Vec::new();
    for _ in 0..2 {
        let mut command = sandbox.command(&["match", "words", "--lines"]);
        command.env("WIKI_TIMINGS", &path);
        let output = sandbox.observe(command)?;
        assert!(output.status.success(), "{output}");
        assert_eq!(output.stdout, "page.md:1: Some words.\n");
        assert!(output.stderr.is_empty(), "{output}");

        let records = records(&path)?;
        assert!(records.starts_with(&previous));
        let added = &records[previous.len()..];
        for stage in ["walk", "read"] {
            assert!(added.iter().any(|row| row["stage"] == stage), "{added:?}");
        }
        let git = added
            .iter()
            .find(|row| row["stage"] == "git")
            .expect("a timed git call");
        assert!(
            git["args"].as_array().is_some_and(|args| !args.is_empty()),
            "{git}"
        );
        previous = records;
    }
    Ok(())
}

/// Checks that a readerless FIFO and /dev/null both leave the command's output intact.
#[test_case("WIKI_TRACE" ; "identity")]
#[test_case("WIKI_TIMINGS" ; "timings")]
fn special_files_do_not_block_reporting(variable: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("page.md"), "Some words.\n")?;
    let fifo = sandbox.home().join("records");
    let made = Command::new("mkfifo").arg(&fifo).status()?;
    anyhow::ensure!(made.success(), "mkfifo failed");
    for path in [fifo.as_path(), Path::new("/dev/null")] {
        let mut command = sandbox.command(&["match", "words", "--lines"]);
        command
            .env(variable, path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = Spawned::new(command)?.finish()?;
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"page.md:1: Some words.\n");
        assert!(output.stderr.is_empty(), "{output:?}");
    }
    Ok(())
}

/// Checks that publishing a page times both the update and the cache refresh.
#[test]
fn writes_include_the_cache_refresh() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join("page.md"), "Some words.\n")?;
    let path = sandbox.home().join("timings");
    let mut command = sandbox.command(&["update"]);
    command.env("WIKI_TIMINGS", &path);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");

    let records = records(&path)?;
    let stages: Vec<_> = records
        .iter()
        .filter_map(|row| row["stage"].as_str())
        .collect();
    assert!(stages.contains(&"rules"), "{stages:?}");
    assert!(stages.ends_with(&["walk", "read", "output"]), "{stages:?}");
    Ok(())
}
