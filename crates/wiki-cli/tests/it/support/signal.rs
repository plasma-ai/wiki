//! The sender of signals, for the tests that stop a run.

use std::env;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;

use crate::support::TestResult;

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
