//! An operation's result and the notices it emitted along the way.

use crate::notice::Notice;

/// Notices survive failure so the CLI can print them before the error.
#[derive(Debug)]
#[must_use]
pub struct Run<T, E> {
    /// The result of the operation.
    pub result: Result<T, E>,
    /// Notices in emission order, including those from a failed operation.
    pub notices: Vec<Notice>,
}

impl<T, E> Run<T, E> {
    /// Collects notices even when the operation returns early with `?`.
    pub(crate) fn collect(operation: impl FnOnce(&mut Vec<Notice>) -> Result<T, E>) -> Self {
        let mut notices = Vec::new();
        let result = operation(&mut notices);
        Self { result, notices }
    }

    /// Appends this run's notices to its caller's before returning the result.
    pub(crate) fn into_result(self, notices: &mut Vec<Notice>) -> Result<T, E> {
        notices.extend(self.notices);
        self.result
    }
}
