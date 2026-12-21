//! Helpers shared by the tests in this binary.

use std::fs;
use std::path::Path;

#[cfg(target_os = "linux")]
mod acl;
mod context;
mod fifo;
mod git;

#[cfg(target_os = "linux")]
pub(crate) use acl::default_acl;
pub(crate) use context::running;
pub(crate) use fifo::fifo;
pub(crate) use git::git;
pub(crate) use git::git_on;
pub(crate) use git::path;
pub(crate) use git::vars;

/// The result a fallible test returns.
pub(crate) type TestResult<T = ()> = anyhow::Result<T>;

/// Writes a fixture tree of relative paths and their literal contents.
pub(crate) fn files(root: &Path, files: &[(&str, &str)]) -> TestResult {
    for (name, text) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().expect("a fixture file has a parent"))?;
        fs::write(path, text)?;
    }
    Ok(())
}
