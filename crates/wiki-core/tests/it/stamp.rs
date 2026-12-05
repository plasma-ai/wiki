//! Tests for the stamps of a block as v1 reads them back.
//!
//! The probe's `stamp_instant`, `updated_stamp` and `settle_stamps` hold
//! those readers to v1's on drawn stamps and blocks. These tests pin what
//! no drawn case reaches: v1's test of a file edited since its stamp, which
//! reads the period of a stamp in the policy's zone, and the comparison of
//! two times on a zone's clock across a change of it.

use std::fs;
use std::fs::File;
use std::fs::FileTimes;
use std::path::PathBuf;
use std::time::Duration;
use std::time::UNIX_EPOCH;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::settings::TimestampPolicy;
use wiki_core::stamp;
use wiki_pytext::time::Format;
use wiki_pytext::time::TzInfo;

use crate::support::TestResult;

/// The zone of the tests: seven hours west of UTC, as Denver's clocks are
/// in winter, with no transition.
const ZONE: &str = "Test/Mountain";

/// The offset of [`ZONE`] from UTC, in seconds.
const OFFSET: i32 = -7 * 3600;

/// Midnight of 2020-01-01 in [`ZONE`], in seconds since the epoch.
const MIDNIGHT: u64 = 1_577_862_000;

/// A temporary folder that holds a folder of zone files.
struct Sandbox {
    guard: TempDir,
    /// The folder of zone files, which holds [`ZONE`].
    zones: PathBuf,
}

impl Sandbox {
    /// Makes a sandbox with its zone file.
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let zones = guard.path().join("zones");
        fs::create_dir_all(zones.join("Test"))?;
        fs::write(zones.join(ZONE), fixed_zone(OFFSET))?;
        Ok(Self { guard, zones })
    }

    /// Returns the timestamp policy of `format` in [`ZONE`].
    fn policy(&self, format: &str) -> TestResult<TimestampPolicy> {
        Ok(TimestampPolicy {
            format: Format::new(format)?,
            format_text: format.to_owned(),
            zone: TzInfo::zoneinfo(ZONE, std::slice::from_ref(&self.zones))?,
            zone_key: Some(ZONE.to_owned()),
        })
    }
}

/// Returns the TZif data of a zone of version 1 whose one local time type
/// is `offset` seconds from UTC, named `ABC`, with no transition.
fn fixed_zone(offset: i32) -> Vec<u8> {
    let mut data = b"TZif".to_vec();
    data.extend([0; 16]);
    // The counts of the UT and standard indicators, the leap seconds, the
    // transitions, the local time types and the bytes of the names.
    for count in [0_u32, 0, 0, 0, 1, 4] {
        data.extend(count.to_be_bytes());
    }
    data.extend(offset.to_be_bytes());
    data.extend([0, 0]);
    data.extend(b"ABC\0");
    data
}

/// Checks that a stamp of a format of the date alone names a whole day in
/// the policy's zone: a hand edit late on that local day, already the next
/// day in UTC, is within the stamp's period, and one on the next local day
/// is an edit.
#[test_case(23, false ; "same-local-day")]
#[test_case(36, true ; "next-local-day")]
fn test_update_reads_a_stamp_period_in_the_policy_zone(hours: u64, restamped: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let policy = sandbox.policy("%Y-%m-%d")?;
    let block = wiki_format::build_frontmatter("notes/edited", "2020-01-01", "2020-01-01", "...");
    let page = sandbox.guard.path().join("edited.md");
    fs::write(
        &page,
        format!("{}\n\n# notes/edited\n\nEdited.\n", block.as_str()),
    )?;
    let moment = UNIX_EPOCH + Duration::from_secs(MIDNIGHT + hours * 3600);
    File::options()
        .write(true)
        .open(&page)?
        .set_times(FileTimes::new().set_modified(moment))?;
    let text = fs::read(&page)?;
    let stamp = stamp::updated_stamp(Some(str::from_utf8(&text)?))?
        .ok_or_else(|| anyhow::anyhow!("the page should hold a stamp"))?;
    assert_eq!(stamp, "2020-01-01");
    let modified = fs::metadata(&page)?.modified()?;
    assert_eq!(
        !stamp::last_write_stamped(&stamp, modified, &policy)?,
        restamped
    );
    Ok(())
}

/// Checks that a write within the grace after a stamp's moment is the
/// write that stamped the file, whether the stamp takes the zone's clock or
/// names an offset of its own, and that a write at the grace's end, or
/// hours past a moment, is not.
#[test_case("%Y-%m-%dT%H:%M:%S", "2020-01-01T00:00:00", 0, true ; "zoned at the moment")]
#[test_case("%Y-%m-%dT%H:%M:%S", "2020-01-01T00:00:00", 59, true ; "zoned within the grace")]
#[test_case("%Y-%m-%dT%H:%M:%S", "2020-01-01T00:00:00", 60, false ; "zoned past the grace")]
#[test_case("%Y-%m-%dT%H:%M:%S%z", "2020-01-01T07:00:00+0000", 30, true ; "an offset of its own")]
#[test_case("%Y-%m-%dT%H:%M:%S%z", "2020-01-01T00:00:00+0000", 30, false ; "an offset seven hours off")]
fn a_write_within_the_grace_is_the_stamping_write(
    format: &str,
    stamp: &str,
    seconds: u64,
    stamped: bool,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let policy = sandbox.policy(format)?;
    let modified = UNIX_EPOCH + Duration::from_secs(MIDNIGHT + seconds);
    assert_eq!(
        stamp::last_write_stamped(stamp, modified, &policy)?,
        stamped
    );
    Ok(())
}
