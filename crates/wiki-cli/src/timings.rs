//! The timings record, which tells a harness how long each stage of a run
//! took.

use std::fs::OpenOptions;
use std::io;
use std::io::Write as _;
use std::path::Path;

use serde_json::json;
use wiki_core::timing::Stage;
use wiki_core::timing::Timing;

/// Appends one line of JSON for each of `timings` to the file at `path`: the
/// stage's name, the arguments of a git child, and the wall time in seconds.
///
/// A harness reads a missing record as a failed run, which is all a failure
/// here needs: nothing is reported.
pub(crate) fn append(path: &Path, timings: &[Timing]) {
    // A failed write leaves the run's records missing, and that is the
    // report.
    let _ = write(path, timings);
}

/// Writes the records in one call, so the records of several processes
/// appended to one file do not mix.
fn write(path: &Path, timings: &[Timing]) -> io::Result<()> {
    let mut records = String::new();
    for timing in timings {
        let seconds = timing.wall.as_secs_f64();
        let record = match &timing.stage {
            Stage::Walk => json!({"stage": "walk", "seconds": seconds}),
            Stage::Git { args } => json!({"stage": "git", "args": args, "seconds": seconds}),
            Stage::Read => json!({"stage": "read", "seconds": seconds}),
            Stage::Rules => json!({"stage": "rules", "seconds": seconds}),
            Stage::Output => json!({"stage": "output", "seconds": seconds}),
        };
        records.push_str(&record.to_string());
        records.push('\n');
    }
    let mut file = OpenOptions::new().append(true).create(true).open(path)?;
    file.write_all(records.as_bytes())
}
