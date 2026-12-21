//! What an operation takes from the run that calls it.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Instant;

use crate::timing::Stage;
use crate::timing::Timings;

/// What an operation takes from the run that calls it, rather than from the
/// wiki: whether the run has been asked to stop, and where the wall time of
/// each stage is recorded, if anywhere.
///
/// An operation checks it between units of work and returns [`Interrupted`]
/// once it is set, so the run unwinds and every destructor cleans up.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// Set once the run has been asked to stop.
    interrupted: &'a AtomicBool,
    /// Where each stage's wall time is recorded, when the run records them.
    timings: Option<&'a Timings>,
    /// Set once the caller has given up the operation's answer, where it
    /// may.
    abandoned: Option<&'a AtomicBool>,
}

impl<'a> Context<'a> {
    /// Creates the context of a run that `interrupted` marks as asked to stop,
    /// which records no timings.
    pub fn new(interrupted: &'a AtomicBool) -> Self {
        Self {
            interrupted,
            timings: None,
            abandoned: None,
        }
    }

    /// Returns this context, recording the wall time of each stage in
    /// `timings`.
    #[must_use]
    pub fn with_timings(self, timings: &'a Timings) -> Self {
        Self {
            timings: Some(timings),
            ..self
        }
    }

    /// Returns this context, whose answer the caller gives up once
    /// `abandoned` is set: a child the operation waits for is then stopped
    /// at once.
    #[must_use]
    pub fn with_abandon(self, abandoned: &'a AtomicBool) -> Self {
        Self {
            abandoned: Some(abandoned),
            ..self
        }
    }

    /// Returns whether the caller has given up the operation's answer.
    pub fn abandoned(&self) -> bool {
        self.abandoned
            .is_some_and(|abandoned| abandoned.load(Ordering::Acquire))
    }

    /// Runs `work` as the stage `stage` names, and records its wall time
    /// where the run records timings; `stage` is called only then.
    pub fn time<T>(&self, stage: impl FnOnce() -> Stage, work: impl FnOnce() -> T) -> T {
        let Some(timings) = self.timings else {
            return work();
        };
        let started = Instant::now();
        let done = work();
        timings.record(stage(), started.elapsed());
        done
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

/// Implements `From` for an error that reports interrupts separately.
///
/// `from_interruptible!(UpdateError, WalkError, Walk)` maps a stopped walk
/// to `UpdateError::Interrupted` and other failures to `UpdateError::Walk`.
macro_rules! from_interruptible {
    ($outer:ident, $inner:ident, $variant:ident) => {
        /// An interrupt becomes this error's own variant, so a caller finds it one
        /// level down.
        impl From<$inner> for $outer {
            fn from(error: $inner) -> Self {
                match error {
                    $inner::Interrupted(interrupted) => Self::Interrupted(interrupted),
                    error => Self::$variant(error),
                }
            }
        }
    };
}

pub(crate) use from_interruptible;
