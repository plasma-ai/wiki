//! Helpers shared by the tests in this binary.

/// The result a fallible test returns.
pub(crate) type TestResult<T = ()> = anyhow::Result<T>;

/// Drops what a call returned: a property test that makes the call asks
/// only that it returns.
pub(crate) fn ran<T>(_answer: T) {}
