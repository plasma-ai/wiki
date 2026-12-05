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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use super::*;

    /// Checks that each stage is written as one line, under its name, with
    /// the arguments of a git child, and that a second run's lines follow the
    /// first's.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the records are the binary's own text, which no rule of a wiki covers"
    )]
    fn each_stage_is_one_line_of_json() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("timings");
        let wall = Duration::from_millis(1_500);
        let stages = [
            Stage::Walk,
            Stage::Git {
                args: vec!["status".to_owned()],
            },
            Stage::Read,
            Stage::Rules,
            Stage::Output,
        ];
        let timings: Vec<Timing> = stages
            .into_iter()
            .map(|stage| Timing { stage, wall })
            .collect();
        append(&path, &timings[..1]);
        append(&path, &timings[1..]);
        assert_eq!(
            fs::read_to_string(&path)?,
            concat!(
                "{\"seconds\":1.5,\"stage\":\"walk\"}\n",
                "{\"args\":[\"status\"],\"seconds\":1.5,\"stage\":\"git\"}\n",
                "{\"seconds\":1.5,\"stage\":\"read\"}\n",
                "{\"seconds\":1.5,\"stage\":\"rules\"}\n",
                "{\"seconds\":1.5,\"stage\":\"output\"}\n",
            )
        );
        Ok(())
    }
}
