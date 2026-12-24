//! Worker counts and the limit on open files.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::tree::tree;

/// Checks that a bad thread count names its value and prevents the first write.
#[test]
fn invalid_worker_counts_stop_installation() -> TestResult {
    let sandbox = Sandbox::new()?;
    let before = tree(&sandbox.work())?;
    let invalid = [
        "0",
        "257",
        "-1",
        "+4",
        " 4",
        "4.0",
        "４",
        "99999999999999999999999",
    ];
    for (value, shown) in invalid
        .into_iter()
        .map(|value| (OsStr::new(value), value))
        .chain([(OsStr::from_bytes(b"4\xff"), "4\u{fffd}")])
    {
        let mut command = sandbox.command(&["install", "--project"]);
        command.env("WIKI_THREADS", value);
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(2), "{output}");
        assert!(output.stdout.is_empty(), "{output}");
        assert_eq!(
            output.stderr,
            format!("error: WIKI_THREADS must be a positive integer up to 256, not {shown:?}\n")
        );
        assert_eq!(tree(&sandbox.work())?, before);
    }
    Ok(())
}

/// Checks that a file limit preserves hit order and warns only for an explicit reduction.
#[test]
fn a_low_file_limit_reduces_parallelism_without_losing_results() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    for name in ["c", "a", "b"] {
        fs::write(root.join(format!("{name}.md")), format!("hit {name}\n"))?;
    }
    for (count, warning) in [
        ("", ""),
        ("1", ""),
        ("002", ""),
        (
            "008",
            "warning: WIKI_THREADS names 8 threads, but the limit of 37 open files leaves room for 2; running 2\n",
        ),
    ] {
        let mut command = sandbox.shell("ulimit -S -n 37 && exec \"$0\" -q match hit --lines");
        command.env("WIKI_THREADS", count);
        let output = sandbox.observe(command)?;
        assert!(output.status.success(), "{count:?}: {output}");
        assert_eq!(
            output.stdout,
            "a.md:1: hit a\nb.md:1: hit b\nc.md:1: hit c\n"
        );
        assert_eq!(output.stderr, warning, "{count:?}");
    }
    Ok(())
}
