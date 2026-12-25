//! Wall times for `WIKI_TIMINGS`, recorded in completion order.

use std::sync::Mutex;
use std::time::Duration;

/// Stage durations can overlap. The walk includes the time it waits for Git.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    /// The walk of the tree, from the listing of its folders to the fence.
    Walk,
    /// One git child, from its start to its end.
    Git {
        /// The arguments after `git -C <folder>`.
        args: Vec<String>,
    },
    /// Reading and parsing files.
    Read,
    /// Evaluating rules on the parsed files.
    Rules,
    /// Writing planned files and refreshing caches.
    Output,
}

/// One stage a run went through, and how long it took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timing {
    /// The stage.
    pub stage: Stage,
    /// Its wall time.
    pub wall: Duration,
}

/// Workers record stages as they finish, which can happen concurrently.
#[derive(Debug, Default)]
pub struct Timings {
    recorded: Mutex<Vec<Timing>>,
}

impl Timings {
    /// Records that `stage` took `wall`.
    pub fn record(&self, stage: Stage, wall: Duration) {
        self.recorded
            .lock()
            .expect("timings lock should not be poisoned")
            .push(Timing { stage, wall });
    }

    /// Returns the recorded stages in completion order.
    pub fn into_timings(self) -> Vec<Timing> {
        self.recorded
            .into_inner()
            .expect("timings lock should not be poisoned")
    }
}
