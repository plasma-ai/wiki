//! One JSON record per completed stage for `WIKI_TIMINGS`.

use std::path::Path;

use serde_json::json;
use wiki_core::timing::Stage;
use wiki_core::timing::Timing;

use crate::trace;

/// Report elapsed seconds and the arguments of any Git subprocess.
pub(crate) fn append(path: &Path, timings: &[Timing]) {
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
    // Missing timing data never changes the command's result.
    let _ = trace::write(path, &records);
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use serde_json::Value;

    use super::*;

    /// Checks that a measured duration is recorded in fractional seconds.
    #[test]
    fn timings_retain_fractional_seconds() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("timings");
        let read = Timing {
            stage: Stage::Read,
            wall: Duration::from_millis(1_250),
        };
        append(&path, &[read]);
        let record: Value = serde_json::from_slice(&fs::read(path)?)?;
        assert_eq!(record["seconds"], 1.25);
        Ok(())
    }
}
