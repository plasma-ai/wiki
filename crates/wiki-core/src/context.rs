//! Cancellation and optional timing shared by operations in one run.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Instant;

use crate::timing::Stage;
use crate::timing::Timings;

/// Operations check for interruption between units of work and return
/// [`Interrupted`] so their destructors can clean up.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    interrupted: &'a AtomicBool,
    timings: Option<&'a Timings>,
    abandoned: Option<&'a AtomicBool>,
}

impl<'a> Context<'a> {
    /// Shares the run's cancellation flag.
    pub fn new(interrupted: &'a AtomicBool) -> Self {
        Self {
            interrupted,
            timings: None,
            abandoned: None,
        }
    }

    /// Records the wall time of each stage.
    #[must_use]
    pub fn with_timings(self, timings: &'a Timings) -> Self {
        Self {
            timings: Some(timings),
            ..self
        }
    }

    /// Lets a caller stop a child process whose result it no longer needs,
    /// without interrupting the whole run.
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

    /// Construct the stage descriptor only when recording timings.
    pub fn time<T>(&self, stage: impl FnOnce() -> Stage, work: impl FnOnce() -> T) -> T {
        let Some(timings) = self.timings else {
            return work();
        };
        let started = Instant::now();
        let result = work();
        timings.record(stage(), started.elapsed());
        result
    }

    /// Checks for cancellation.
    ///
    /// # Errors
    ///
    /// Returns [`Interrupted`] if the run has been asked to stop.
    pub fn check_interrupt(&self) -> Result<(), Interrupted> {
        // Acquire makes earlier stores, including the signal number, visible.
        if self.interrupted.load(Ordering::Acquire) {
            Err(Interrupted)
        } else {
            Ok(())
        }
    }
}

/// The caller requested cancellation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the run was asked to stop")]
pub struct Interrupted;

/// Implements `From` for an error that reports interrupts separately.
///
/// `from_interruptible!(UpdateError, WalkError, Walk)` maps a stopped walk
/// to `UpdateError::Interrupted` and other failures to `UpdateError::Walk`.
macro_rules! from_interruptible {
    ($outer:ident, $inner:ident, $variant:ident) => {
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
