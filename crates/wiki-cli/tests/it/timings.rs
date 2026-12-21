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
    for run in 1..=2 {
        let mut command = sandbox.command(&["match", "words", "--lines"]);
        command.env("WIKI_TIMINGS", &path);
        let output = sandbox.observe(command)?;
        assert!(output.status.success(), "{output}");
        assert_eq!(output.stdout, "page.md:1: Some words.\n");
        assert!(output.stderr.is_empty(), "{output}");

        let records = records(&path)?;
        let stages: Vec<_> = records
            .iter()
            .filter_map(|row| row["stage"].as_str())
            .collect();
        assert_eq!(stages, ["git", "git", "walk", "read"].repeat(run));
        let calls = records.iter().filter(|row| row["stage"] == "git");
        for (row, operation) in calls.zip(["rev-parse", "check-ignore"].repeat(run)) {
            let args = row["args"].as_array().expect("git arguments");
            assert!(args.contains(&Value::from(operation)), "{row}");
        }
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

/// Checks that each write records its own output and the later cache refresh.
#[test_case(&["init", "--path", "w"], &["output", "output"] ; "initialization")]
#[test_case(&["update", "--path", "w"], &["rules", "output", "output"] ; "sweep")]
#[test_case(
    &["new", "sub", "--desc", "A folder.", "--content", "Words.", "--path", "w"],
    &["output", "rules", "output", "output"] ; "section and sweep"
)]
fn writes_include_the_cache_refresh(args: &[&str], expected: &[&str]) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}")?;
    fs::write(root.join("page.md"), "Some words.\n")?;
    let path = sandbox.home().join("timings");
    let mut command = sandbox.command(args);
    command.env("WIKI_TIMINGS", &path);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");

    let records = records(&path)?;
    let stages: Vec<_> = records
        .iter()
        .filter_map(|row| row["stage"].as_str())
        .filter(|name| *name != "git")
        .collect();
    assert!(stages.ends_with(&["walk", "read", "output"]), "{stages:?}");
    let writes: Vec<_> = stages
        .into_iter()
        .filter(|name| matches!(*name, "rules" | "output"))
        .collect();
    assert_eq!(writes, expected);
    Ok(())
}
