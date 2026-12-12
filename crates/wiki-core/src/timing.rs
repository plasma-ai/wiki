//! The wall time of each stage of a run, which a test seam writes out.

use std::sync::Mutex;
use std::time::Duration;

/// A stage of a run whose wall time is recorded.
///
/// A stage may hold another: the walk waits for the git child that draws
/// its fence, so the child's time is also the walk's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    /// The walk of the tree, from the listing of its folders to the fence.
    Walk,
    /// One git child, from its start to its end.
    Git {
        /// The arguments after `git -C <folder>`.
        args: Vec<String>,
    },
    /// The reads of the files a run reads, and the parse of each.
    Read,
    /// The rules a run applies to what it read.
    Rules,
    /// The writes of a run: the files of its plan, and its caches, such as
    /// the word counts.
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

/// The stages of one run, each recorded once it ends.
///
/// The stages of a run may end on several threads, a git child's beside the
/// walk, so the record is shared behind a lock.
#[derive(Debug, Default)]
pub struct Timings {
    /// What is recorded so far, in the order the stages ended.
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

    /// Returns what is recorded, in the order the stages ended.
    pub fn into_timings(self) -> Vec<Timing> {
        self.recorded
            .into_inner()
            .expect("timings lock should not be poisoned")
    }
}
