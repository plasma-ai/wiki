//! What an operation takes from the run that calls it.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

/// What an operation takes from the run that calls it, rather than from the
/// wiki: whether the run has been asked to stop.
///
/// An operation checks it between units of work and returns [`Interrupted`]
/// once it is set, so the run unwinds and every destructor cleans up.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// Set once the run has been asked to stop.
    interrupted: &'a AtomicBool,
}

impl<'a> Context<'a> {
    /// Creates the context of a run that `interrupted` marks as asked to stop.
    pub fn new(interrupted: &'a AtomicBool) -> Self {
        Self { interrupted }
    }

    /// Checks whether the run has been asked to stop.
    ///
    /// # Errors
    ///
    /// Returns [`Interrupted`] once it has.
    pub fn check_interrupt(&self) -> Result<(), Interrupted> {
        // NOTE: `Acquire` pairs with the store that sets the flag, so what
        // the run recorded before it, such as the signal's number, is seen.
        if self.interrupted.load(Ordering::Acquire) {
            Err(Interrupted)
        } else {
            Ok(())
        }
    }
}

/// The failure of an operation that stopped because its run was asked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the run was asked to stop")]
pub struct Interrupted;
