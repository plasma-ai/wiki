//! What an operation returns.

use crate::notice::Notice;

/// What an operation returns: its result, and the notices it emitted on the
/// way, in the order it emitted them.
///
/// The notices survive a failure, so the command line prints what the
/// operation said before it failed, ahead of the error, as v1 does. An
/// operation prints nothing itself: the command line renders each notice,
/// condenses them and routes them to a stream.
#[derive(Debug)]
#[must_use]
pub struct Run<T, E> {
    /// What the operation returned, or why it failed.
    pub result: Result<T, E>,
    /// The notices the operation emitted, a failed one included.
    pub notices: Vec<Notice>,
}
