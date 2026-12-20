//! Tests for `WIKI_THREADS`, the size of the engine's thread pool: which
//! values a command takes, and which runs read it.

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks that a command takes a positive count, and that an empty value
/// reads as unset.
#[test]
fn a_command_takes_a_positive_count() -> TestResult {
    let sandbox = Sandbox::new()?;
    for value in ["1", "4", ""] {
        let mut command = sandbox.command(&["completion", "bash"]);
        command.env("WIKI_THREADS", value);
        let output = sandbox.observe(command)?;
        assert!(output.status.success(), "{value:?}: {output}");
        assert!(output.stderr.is_empty(), "{value:?}: {output}");
    }
    Ok(())
}

/// Checks that a command refuses a value that is no positive count before
/// it does anything else, and that what the parser answers itself reads no
/// count.
#[test]
fn a_command_refuses_a_count_that_is_not_positive() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["completion", "bash"]);
    command.env("WIKI_THREADS", "0");
    assert_snapshot!(sandbox.observe(command)?, @r#"
    ------- stderr -------
    error: WIKI_THREADS must be a positive integer up to 256, not "0"
    [exit status: 2]
    "#);
    for args in [&["--version"][..], &["--help"], &["completion", "--help"]] {
        let mut command = sandbox.command(args);
        command.env("WIKI_THREADS", "0");
        let output = sandbox.observe(command)?;
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output}");
    }
    Ok(())
}
