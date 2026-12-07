//! Helpers shared by the tests in this binary.

mod context;
mod fifo;
mod git;

pub(crate) use context::running;
pub(crate) use fifo::fifo;
pub(crate) use git::git;
pub(crate) use git::git_on;
pub(crate) use git::path;
pub(crate) use git::vars;

/// The result a fallible test returns.
pub(crate) type TestResult<T = ()> = anyhow::Result<T>;

/// Drops what a call returned: a property test that makes the call asks
/// only that it returns.
pub(crate) fn ran<T>(_answer: T) {}
