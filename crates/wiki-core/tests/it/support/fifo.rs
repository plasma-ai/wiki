//! The maker of FIFOs, for the tests of a page that becomes one.

use std::path::Path;
use std::process::Command;

use crate::support::TestResult;

/// Makes a FIFO at `path`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs `mkfifo` from its own `PATH`"
)]
pub(crate) fn fifo(path: &Path) -> TestResult {
    // NOTE: The standard library makes no FIFO, and the tests take no crate
    // that does.
    let made = Command::new("mkfifo").arg(path).status()?;
    anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
    Ok(())
}
