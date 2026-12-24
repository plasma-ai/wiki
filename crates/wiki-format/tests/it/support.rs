//! Support shared by this crate's integration tests.

/// The result a fallible test returns.
pub(crate) type TestResult<T = ()> = anyhow::Result<T>;
