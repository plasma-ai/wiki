//! Tests for the stamps of a block as v1 reads them back.
//!
//! The probe holds each reader to v1's on drawn stamps and blocks, with
//! the times of a file's last write. These tests pin v1's test of a file
//! edited since its stamp, which reads the period of a stamp in the
//! policy's zone, what each reader answers at the edges no drawn case is
//! sure to reach, and the comparison of two times on a zone's clock across
//! a change of it, where it differs from the order of their instants.

use std::fs;
use std::fs::File;
use std::fs::FileTimes;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::settings::TimestampPolicy;
use wiki_core::stamp;
use wiki_core::stamp::StampError;
use wiki_core::stamp::StampMoment;
use wiki_pytext::time::Format;
use wiki_pytext::time::TzInfo;

use crate::support::TestResult;

/// The zone of the tests: seven hours west of UTC, as Denver's clocks are
/// in winter, with no transition.
const ZONE: &str = "Test/Mountain";

/// A zone whose clocks change: seven hours west of UTC, and six from the
/// spring of 2020 to its autumn, as Denver's clocks were.
const SHIFTING: &str = "Test/Shifting";

/// The offset of [`ZONE`] from UTC, in seconds.
const OFFSET: i32 = -7 * 3600;

/// The offset of [`SHIFTING`] from UTC in its summer, in seconds.
const SUMMER_OFFSET: i32 = -6 * 3600;

/// The instant [`SHIFTING`]'s clocks skip from 02:00 to 03:00 on
/// 2020-03-08, in seconds since the epoch.
const SPRING_FORWARD: i32 = 1_583_658_000;

/// The instant [`SHIFTING`]'s clocks fall back from 02:00 to 01:00 on
/// 2020-11-01, in seconds since the epoch.
const FALL_BACK: i32 = 1_604_217_600;

/// Midnight of 2020-01-01 in [`ZONE`], in seconds since the epoch.
const MIDNIGHT: i64 = 1_577_862_000;

/// The format of a stamp to the second, with no offset.
const SECONDS: &str = "%Y-%m-%dT%H:%M:%S";

/// The format of a stamp to the second, with its offset.
const OFFSET_SECONDS: &str = "%Y-%m-%dT%H:%M:%S%z";

/// The format of the stamps the merges of the tests settle.
const MERGE_FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";

/// A stamp of [`MERGE_FORMAT`].
const EARLY: &str = "2026-01-01T00:00:00Z";

/// A stamp of [`MERGE_FORMAT`] a day after [`EARLY`].
const LATE: &str = "2026-01-02T00:00:00Z";

/// The opening of a block whose body three byte order marks open, where v1
/// reads the key line of each field on the line above it.
const MARKED: &str = "---\n\u{feff}\u{feff}\u{feff}\n";

/// A temporary folder that holds a folder of zone files.
struct Sandbox {
    guard: TempDir,
    /// The folder of zone files, which holds [`ZONE`] and [`SHIFTING`].
    zones: PathBuf,
}

impl Sandbox {
    /// Makes a sandbox with its zone files.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the zone files of the folder it builds, which nothing reads yet"
    )]
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let zones = guard.path().join("zones");
        fs::create_dir_all(zones.join("Test"))?;
        fs::write(zones.join(ZONE), fixed_zone(OFFSET))?;
        fs::write(zones.join(SHIFTING), shifting_zone())?;
        Ok(Self { guard, zones })
    }

    /// Returns the timestamp policy of `format` in [`ZONE`].
    fn policy(&self, format: &str) -> TestResult<TimestampPolicy> {
        self.policy_in(ZONE, format)
    }

    /// Returns the timestamp policy of `format` in `zone`.
    fn policy_in(&self, zone: &str, format: &str) -> TestResult<TimestampPolicy> {
        Ok(TimestampPolicy {
            format: Format::new(format)?,
            format_text: format.to_owned(),
            zone: TzInfo::zoneinfo(zone, std::slice::from_ref(&self.zones))?,
            zone_key: Some(zone.to_owned()),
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

/// Returns the TZif data of [`SHIFTING`], a zone of version 1 with two
/// transitions: to its summer time at [`SPRING_FORWARD`], and back at
/// [`FALL_BACK`].
fn shifting_zone() -> Vec<u8> {
    let mut data = b"TZif".to_vec();
    data.extend([0; 16]);
    // The counts, as in a fixed zone's data.
    for count in [0_u32, 0, 0, 2, 2, 8] {
        data.extend(count.to_be_bytes());
    }
    data.extend(SPRING_FORWARD.to_be_bytes());
    data.extend(FALL_BACK.to_be_bytes());
    // The type each transition leads to, then the two types: the offset,
    // whether it is summer time, and where its name starts.
    data.extend([1, 0]);
    data.extend(OFFSET.to_be_bytes());
    data.extend([0, 0]);
    data.extend(SUMMER_OFFSET.to_be_bytes());
    data.extend([1, 4]);
    data.extend(b"MST\0MDT\0");
    data
}

/// Returns the time `seconds` and `nanoseconds` after the epoch.
fn time(seconds: i64, nanoseconds: u32) -> SystemTime {
    let whole = Duration::from_secs(seconds.unsigned_abs());
    let second = if seconds < 0 {
        UNIX_EPOCH - whole
    } else {
        UNIX_EPOCH + whole
    };
    second + Duration::from_nanos(u64::from(nanoseconds))
}

/// Returns a page whose block holds the stamps `created` and `updated`,
/// each where it is given.
fn page(created: Option<&str>, updated: Option<&str>) -> String {
    let mut lines = vec!["---".to_owned(), "name: page".to_owned()];
    lines.extend(created.map(|stamp| format!("created: {stamp}")));
    lines.extend(updated.map(|stamp| format!("updated: {stamp}")));
    lines.push("---\n\n# Page\n".to_owned());
    lines.join("\n")
}

/// Checks that a stamp of a format of the date alone names a whole day in
/// the policy's zone: a hand edit late on that local day, already the next
/// day in UTC, is within the stamp's period, and one on the next local day
/// is an edit.
#[test_case(23, false ; "same-local-day")]
#[test_case(36, true ; "next-local-day")]
fn update_reads_a_stamp_period_in_the_policy_zone(hours: i64, restamped: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let policy = sandbox.policy("%Y-%m-%d")?;
    let block = wiki_format::build_frontmatter("notes/edited", "2020-01-01", "2020-01-01", "...");
    let page = sandbox.guard.path().join("edited.md");
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the page it edits, which nothing reads yet"
    )]
    fs::write(
        &page,
        format!("{}\n\n# notes/edited\n\nEdited.\n", block.as_str()),
    )?;
    let moment = time(MIDNIGHT + hours * 3600, 0);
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
/// names an offset of its own, and that a write at the grace's end, before
/// the moment, hours past it or beside a stamp that does not read is not.
/// A time is read to the microsecond, its fraction rounded half to even
/// and carried into the next second, on either side of the epoch; and a
/// stamp with no offset is compared on the zone's clock, which repeats an
/// hour as it falls back.
#[test_case(ZONE, SECONDS, "2020-01-01T00:00:00", MIDNIGHT, 0, true ; "zoned at the moment")]
#[test_case(ZONE, SECONDS, "2020-01-01T00:00:00", MIDNIGHT + 59, 0, true ; "zoned within the grace")]
#[test_case(ZONE, SECONDS, "2020-01-01T00:00:00", MIDNIGHT + 60, 0, false ; "zoned past the grace")]
#[test_case(ZONE, SECONDS, "2020-01-01T00:01:00", MIDNIGHT, 0, false ; "before the moment")]
#[test_case(ZONE, SECONDS, "not a stamp", MIDNIGHT, 0, false ; "a stamp that does not read")]
#[test_case(ZONE, OFFSET_SECONDS, "2020-01-01T07:00:00+0000", MIDNIGHT + 30, 0, true ; "an offset of its own")]
#[test_case(ZONE, OFFSET_SECONDS, "2020-01-01T00:00:00+0000", MIDNIGHT + 30, 0, false ; "an offset seven hours off")]
#[test_case(ZONE, SECONDS, "2020-01-01T00:00:00", MIDNIGHT + 59, 999_999_000, true ; "a fraction short of the grace")]
#[test_case(ZONE, SECONDS, "2020-01-01T00:00:00", MIDNIGHT + 59, 999_999_600, false ; "a fraction carried to the grace")]
#[test_case(ZONE, SECONDS, "1969-12-31T16:59:58", -2, 0, true ; "a whole second before the epoch")]
#[test_case(ZONE, SECONDS, "1969-12-31T16:59:30", -2, 500_000_000, true ; "a fraction before the epoch")]
#[test_case(SHIFTING, SECONDS, "2020-11-01T01:30:00", 1_604_219_410, 0, true ; "an hour and ten seconds across the fall")]
#[test_case(SHIFTING, SECONDS, "2020-11-01T01:30:00", 1_604_215_870, 0, false ; "seventy seconds before the fall")]
fn a_write_within_the_grace_is_the_stamping_write(
    zone: &str,
    format: &str,
    stamp: &str,
    seconds: i64,
    nanoseconds: u32,
    stamped: bool,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let policy = sandbox.policy_in(zone, format)?;
    let modified = time(seconds, nanoseconds);
    assert_eq!(
        stamp::last_write_stamped(stamp, modified, &policy)?,
        stamped
    );
    Ok(())
}

/// Checks that a time past the years Python's `datetime` holds, or a
/// stamp whose grace ends past them, is an error, as v1 raises.
#[test_case(OFFSET_SECONDS, "9999-12-31T23:59:30+0000", 253_402_300_780 ; "a grace past the last second")]
#[test_case(SECONDS, "2020-01-01T00:00:00", i64::MAX ; "a time past 64 bits of seconds")]
fn a_time_past_the_years_python_holds_is_an_error(
    format: &str,
    stamp: &str,
    seconds: i64,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let policy = sandbox.policy(format)?;
    assert!(stamp::last_write_stamped(stamp, time(seconds, 0), &policy).is_err());
    Ok(())
}

/// Checks that a stamp with no offset takes its zone at the offset in
/// force before a change of the clock, inside the hour the spring skips
/// and the hour the autumn repeats alike.
#[test_case("2020-03-08T02:30:00", OFFSET, 1_583_659_800 ; "inside the gap")]
#[test_case("2020-11-01T01:30:00", SUMMER_OFFSET, 1_604_215_800 ; "inside the fold")]
fn a_stamp_takes_the_offset_before_a_change_of_the_clock(
    stamp: &str,
    offset: i32,
    instant: i64,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let policy = sandbox.policy_in(SHIFTING, SECONDS)?;
    let Some(StampMoment::Zoned(moment)) = stamp::stamp_instant(stamp, &policy) else {
        anyhow::bail!("{stamp} should read as a time on the zone's clock");
    };
    let read = moment.offset().map(|offset| offset.microseconds());
    assert_eq!(read, Some(i64::from(offset) * 1_000_000));
    assert_eq!(moment.timestamp_micros(), Some(instant * 1_000_000));
    Ok(())
}

/// Checks the `updated` stamp read of a text: none for no text or a text
/// with no block, and the block's own.
#[test_case(None, None ; "no text")]
#[test_case(Some("Text.\n"), None ; "no block")]
#[test_case(Some("---\nname: page\nupdated: u\n---\n"), Some("u") ; "a stamp")]
fn a_text_reads_its_updated_stamp(text: Option<&str>, stamp: Option<&str>) -> TestResult {
    assert_eq!(stamp::updated_stamp(text)?.as_deref(), stamp);
    Ok(())
}

/// Checks that a merge settles each side's stamps: the later `updated`
/// stamp and, over a base with no `created` stamp, the earlier `created`
/// stamp land on both sides, a tie keeps both, and a side with no block or
/// a stamp the format does not read leaves both as they are. Stamps with no
/// offset compare on the zone's clock: across the hour the spring skips,
/// the later by the clock wins, though it names the earlier instant.
#[test_case(ZONE, &page(Some(EARLY), Some(EARLY)), &page(Some(EARLY), Some(EARLY)), &page(Some(EARLY), Some(LATE)), (&page(Some(EARLY), Some(LATE)), &page(Some(EARLY), Some(LATE))) ; "the later updated stamp lands on ours")]
#[test_case(ZONE, &page(Some(EARLY), Some(EARLY)), &page(Some(EARLY), Some(LATE)), &page(Some(EARLY), Some(EARLY)), (&page(Some(EARLY), Some(LATE)), &page(Some(EARLY), Some(LATE))) ; "the later updated stamp lands on theirs")]
#[test_case(ZONE, &page(Some(EARLY), Some(EARLY)), &page(Some(EARLY), Some(LATE)), &page(Some(EARLY), Some(LATE)), (&page(Some(EARLY), Some(LATE)), &page(Some(EARLY), Some(LATE))) ; "a tie keeps both")]
#[test_case(ZONE, &page(None, Some(EARLY)), &page(Some(LATE), Some(EARLY)), &page(Some(EARLY), Some(EARLY)), (&page(Some(EARLY), Some(EARLY)), &page(Some(EARLY), Some(EARLY))) ; "the earlier created stamp over a base without one")]
#[test_case(ZONE, &page(Some(EARLY), Some(EARLY)), &page(Some(LATE), Some(EARLY)), &page(Some(EARLY), Some(EARLY)), (&page(Some(LATE), Some(EARLY)), &page(Some(EARLY), Some(EARLY))) ; "a base's created stamp keeps both")]
#[test_case(ZONE, &page(Some(EARLY), Some(EARLY)), &page(Some(EARLY), Some("yesterday")), &page(Some(EARLY), Some(LATE)), (&page(Some(EARLY), Some("yesterday")), &page(Some(EARLY), Some(LATE))) ; "a stamp the format does not read")]
#[test_case(ZONE, &page(Some(EARLY), Some(EARLY)), "Text with no block.\n", &page(Some(EARLY), Some(LATE)), ("Text with no block.\n", &page(Some(EARLY), Some(LATE))) ; "a side with no block")]
#[test_case(SHIFTING, &page(None, Some("2020-03-08T02:30:00")), &page(None, Some("2020-03-08T02:30:00")), &page(None, Some("2020-03-08T03:10:00")), (&page(None, Some("2020-03-08T03:10:00")), &page(None, Some("2020-03-08T03:10:00"))) ; "the later by the clock across the gap")]
fn a_merge_settles_the_stamps_of_both_sides(
    zone: &str,
    base: &str,
    ours: &str,
    theirs: &str,
    settled: (&str, &str),
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let format = if zone == SHIFTING {
        SECONDS
    } else {
        MERGE_FORMAT
    };
    let policy = sandbox.policy_in(zone, format)?;
    let (ours, theirs) = stamp::settle_stamps(base, ours, theirs, &policy)?;
    assert_eq!((ours.as_str(), theirs.as_str()), settled);
    Ok(())
}

/// Checks that a read or a restamp of a field whose key line holds no colon
/// fails with Python's words for v1's `IndexError`: the `updated` stamp of
/// a text, the `created` stamp of a merge's base, and the restamp of the
/// side that takes the later stamp.
#[test]
fn a_field_with_no_key_line_fails_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let policy = sandbox.policy(MERGE_FORMAT)?;
    let listed = |key: &str| format!("{MARKED}{key}:\n  - a\n---\n");
    let late = page(Some(EARLY), Some(LATE));
    let failed = [
        stamp::updated_stamp(Some(&listed("updated"))).map(|_| ()),
        stamp::settle_stamps(&listed("created"), &late, &late, &policy).map(|_| ()),
        stamp::settle_stamps(
            &late,
            &format!("{MARKED}updated: {EARLY}\n---\n"),
            &late,
            &policy,
        )
        .map(|_| ()),
    ];
    for failed in failed {
        let Err(error @ StampError::NoKeyLine { .. }) = failed else {
            anyhow::bail!("{failed:?} should fail");
        };
        assert_eq!(error.to_string(), "list index out of range");
    }
    Ok(())
}
