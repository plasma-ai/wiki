//! The sender of signals, for the tests that stop a run.

use std::env;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;

use crate::support::TestResult;

/// The number of SIGHUP.
pub(crate) const SIGHUP: i32 = 1;

/// The number of SIGINT.
pub(crate) const SIGINT: i32 = 2;

/// The number of SIGQUIT.
pub(crate) const SIGQUIT: i32 = 3;

/// The number of SIGTERM.
pub(crate) const SIGTERM: i32 = 15;

/// The longest a test waits for a run to reach a step, or to end once it is
/// asked to stop, far above the time it needs on a loaded machine.
pub(crate) const DEADLINE: Duration = Duration::from_secs(10);

/// How often a test looks whether a run has reached a step or ended.
pub(crate) const POLL: Duration = Duration::from_millis(20);

/// Sends the signal `name`, such as `INT`, to `child`.
///
/// `kill` runs with no environment but the caller's `PATH`, which finds it.
#[expect(
    clippy::disallowed_methods,
    reason = "the harness finds `kill` on its own `PATH`"
)]
pub(crate) fn send(child: &Child, name: &str) -> TestResult {
    let mut command = Command::new("kill");
    command
        .args(["-s", name, &child.id().to_string()])
        .stdin(Stdio::null())
        .env_clear();
    if let Some(path) = env::var_os("PATH") {
        command.env("PATH", path);
    }
    let status = command.status()?;
    anyhow::ensure!(status.success(), "kill failed: {status}");
    Ok(())
}

/// Returns whether the process `pid` is still there, as `kill -0` finds it.
#[expect(
    clippy::disallowed_methods,
    reason = "the harness finds `kill` on its own `PATH`"
)]
pub(crate) fn alive(pid: &str) -> TestResult<bool> {
    let mut command = Command::new("kill");
    command
        .args(["-0", pid])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .env_clear();
    if let Some(path) = env::var_os("PATH") {
        command.env("PATH", path);
    }
    Ok(command.status()?.success())
}
