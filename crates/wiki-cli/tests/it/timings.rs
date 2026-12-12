//! Tests for `WIKI_TIMINGS`, the record of how long each stage of a run
//! took.

use std::fs;
use std::fs::File;

use serde_json::Value;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks that each run under `WIKI_TIMINGS` appends one record for each
/// stage it went through, in the order the stages ended: the git children
/// of the fence, the read of where git keeps the files it reads and the
/// probe, the walk that waits for them, then the reads. Each names its
/// stage and its wall time in seconds, and each child its arguments.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_timed_run_appends_a_record_of_each_stage() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}")?;
    fs::write(root.join("page.md"), "---\nname: page\n---\n")?;
    let request = sandbox.work().join("request");
    let root = root.to_string_lossy();
    fs::write(
        &request,
        format!(r#"{{"name": "floor", "args": {{"root": "{root}", "scope": ""}}}}"#),
    )?;
    let timings = sandbox.home().join("timings");
    for _ in 0..2 {
        let mut command = sandbox.command(&["_probe"]);
        command.stdin(File::open(&request)?);
        command.env("WIKI_TIMINGS", &timings);
        let output = sandbox.observe(command)?;
        assert_eq!(output.to_string(), "{\"returned\":[1,1,1,0,[]]}\n");
    }

    let records = fs::read(&timings)?;
    let records: Vec<Value> = records
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(serde_json::from_slice)
        .collect::<Result<_, _>>()?;
    let stages: Vec<&str> = records
        .iter()
        .filter_map(|record| record["stage"].as_str())
        .collect();
    assert_eq!(stages, ["git", "git", "walk", "read"].repeat(2));
    assert!(
        records.iter().all(|record| record["seconds"].is_f64()),
        "{records:?}"
    );
    assert!(
        records[0]["args"]
            .as_array()
            .is_some_and(|args| args.contains(&Value::from("rev-parse")))
            && records[1]["args"]
                .as_array()
                .is_some_and(|args| args.contains(&Value::from("check-ignore"))),
        "{records:?}"
    );
    Ok(())
}

/// Checks that a writing run records its writes as an output stage: the
/// files of the plan of `update` and `init`, and the index of `new` ahead of
/// its sweep, each ahead of the refresh of the word counts, whose walk,
/// reads and write of the cache follow.
#[test_case(
    &["update", "--path", "w"],
    &["walk", "read", "rules", "output", "walk", "read", "output"] ;
    "update"
)]
#[test_case(
    &["init", "--path", "w"],
    &["walk", "read", "output", "walk", "read", "output"] ;
    "init"
)]
#[test_case(
    &["new", "sub", "--desc", "A folder.", "--content", "Words.", "--path", "w"],
    &["walk", "read", "output", "walk", "read", "rules", "output", "walk", "read", "output"] ;
    "new"
)]
fn a_timed_write_records_its_writes_as_output(args: &[&str], expected: &[&str]) -> TestResult {
    let sandbox = Sandbox::new()?;
    wiki(&sandbox)?;
    let timings = sandbox.home().join("timings");
    let mut command = sandbox.command(args);
    command.env("WIKI_TIMINGS", &timings);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");

    let records = fs::read(&timings)?;
    let records: Vec<Value> = records
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(serde_json::from_slice)
        .collect::<Result<_, _>>()?;
    let stages: Vec<&str> = records
        .iter()
        .filter_map(|record| record["stage"].as_str())
        .filter(|&stage| stage != "git")
        .collect();
    assert_eq!(stages, expected);
    Ok(())
}

/// Makes a declared wiki at `w` in the sandbox's working folder that holds
/// one bare page.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn wiki(sandbox: &Sandbox) -> TestResult {
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}")?;
    fs::write(root.join("page.md"), "Some words.\n")?;
    Ok(())
}
