//! The setter of a folder's default ACL, for the tests of the mode a new
//! file takes on Linux.

use std::path::Path;
use std::process::Command;

use crate::support::TestResult;

/// Gives the folder `folder` the default ACL `spec`, such as
/// `u::rwx,g::rwx,o::---`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs `setfacl` from its own `PATH`"
)]
pub(crate) fn default_acl(folder: &Path, spec: &str) -> TestResult {
    // NOTE: The standard library sets no ACL, and the tests take no crate
    // that does.
    let set = Command::new("setfacl")
        .args(["-d", "-m", spec])
        .arg(folder)
        .status()?;
    anyhow::ensure!(set.success(), "setfacl should set the default ACL");
    Ok(())
}
