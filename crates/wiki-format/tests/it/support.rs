//! Helpers shared by the tests in this binary.

/// Drops what a call returned: a property test that makes the call asks
/// only that it returns.
pub(crate) fn ran<T>(_answer: T) {}
