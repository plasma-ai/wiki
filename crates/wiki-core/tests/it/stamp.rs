//! How the wiki clock and a file's timestamp distinguish edits from generated writes.

use std::fs;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use wiki_core::clock;
use wiki_core::settings::TimestampPolicy;
use wiki_core::stamp;
use wiki_pytext::time::Format;
use wiki_pytext::time::TimeZone;

use crate::support::TestResult;

const LOCAL: &str = "%Y-%m-%dT%H:%M:%S";
const OFFSET: &str = "%Y-%m-%dT%H:%M:%S%:z";

/// Returns a policy using the given format in UTC.
fn utc(format: &str) -> TestResult<TimestampPolicy> {
    Ok(TimestampPolicy {
        format: Format::new(format)?,
        zone: TimeZone::UTC,
    })
}

/// Returns a policy on Denver's clock for 2020, including both clock changes.
fn mountain(format: &str) -> TestResult<TimestampPolicy> {
    let folder = tempfile::tempdir()?;
    let mut data = b"TZif".to_vec();
    data.extend([0; 16]);
    // Two transitions and two local time types in a version 1 zone file.
    for count in [0_u32, 0, 0, 2, 2, 8] {
        data.extend(count.to_be_bytes());
    }
    data.extend(1_583_658_000_i32.to_be_bytes()); // March 8 at 09:00 UTC
    data.extend(1_604_217_600_i32.to_be_bytes()); // November 1 at 08:00 UTC
    data.extend([1, 0]);
    data.extend((-25_200_i32).to_be_bytes());
    data.extend([0, 0]);
    data.extend((-21_600_i32).to_be_bytes());
    data.extend([1, 4]);
    data.extend(b"MST\0MDT\0");
    fs::write(folder.path().join("Mountain"), data)?;
    Ok(TimestampPolicy {
        zone: TimeZone::load("Mountain", &[folder.path().to_owned()])?,
        ..utc(format)?
    })
}

/// Checks that the unpinned clock reads the wall clock to the second.
#[test]
fn an_unpinned_run_uses_the_current_second() -> TestResult {
    let before = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let instant = clock::now(None, &TimeZone::UTC)?;
    let after = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let micros = instant.timestamp_micros().expect("UTC has an offset");
    assert_eq!(micros % 1_000_000, 0);
    assert!((before..=after).contains(&u64::try_from(micros / 1_000_000)?));
    Ok(())
}

/// Checks that only a closed frontmatter block can supply a stamp.
#[test]
fn a_stamp_in_prose_or_an_unclosed_block_is_ignored() -> TestResult {
    let page = "---\nupdated: '2026-01-01' # note\n---\nupdated: body\n";
    assert_eq!(stamp::updated_stamp(page)?.as_deref(), Some("2026-01-01"));
    for text in ["updated: 2026-02-01\n", "---\nupdated: 2026-02-01\n"] {
        assert_eq!(stamp::updated_stamp(text)?, None, "{text:?}");
    }
    Ok(())
}

/// Checks that the grace period includes its start and excludes its end after rounding.
#[test]
fn write_grace_is_half_open_after_microsecond_rounding() -> TestResult {
    let policy = utc(OFFSET)?;
    let stamp = "1970-01-01T01:00:00+0100";
    let end = UNIX_EPOCH + Duration::from_secs(60);
    let tick = Duration::from_micros(1);
    // A fractional offset puts the start of grace exactly 2 or 3 microseconds
    // after the epoch. The half-way writes at 1.5 and 2.5 both round to 2.
    let first = UNIX_EPOCH + Duration::from_nanos(1_500);
    let second = UNIX_EPOCH + Duration::from_nanos(2_500);
    for (stamp, time, stamped) in [
        (stamp, UNIX_EPOCH - tick, false),
        (stamp, UNIX_EPOCH, true),
        (stamp, end - tick, true),
        (stamp, end - Duration::from_nanos(400), false),
        (stamp, end, false),
        ("1970-01-01T00:00:00-00:00:00.000002", first, true),
        ("1970-01-01T00:00:00-00:00:00.000003", second, false),
        ("yesterday", UNIX_EPOCH, false),
    ] {
        assert_eq!(
            stamp::last_write_stamped(stamp, time, &policy)?,
            stamped,
            "{stamp} at {time:?}"
        );
    }
    // A tie just before the epoch rounds to the even microsecond on either side.
    let before = "1969-12-31T23:59:59Z";
    let start = UNIX_EPOCH - Duration::from_secs(1);
    assert!(stamp::last_write_stamped(
        before,
        start - Duration::from_nanos(500),
        &policy
    )?);
    assert!(!stamp::last_write_stamped(
        before,
        start - Duration::from_nanos(501),
        &policy
    )?);
    Ok(())
}

/// Checks that a day stamp covers the whole local day, including the next UTC date.
#[test]
fn a_date_stamp_expires_at_local_midnight() -> TestResult {
    let policy = mountain("%Y-%m-%d")?;
    let midnight = UNIX_EPOCH + Duration::from_secs(1_577_948_400); // Jan 2, 07:00 UTC
    for (nanos, covered) in [(501, true), (500, false), (0, false)] {
        let write = midnight - Duration::from_nanos(nanos);
        assert_eq!(
            stamp::last_write_stamped("2020-01-01", write, &policy)?,
            covered,
            "{write:?}"
        );
    }
    Ok(())
}

/// Checks that an offset fixes the instant while a local stamp follows the repeated hour.
#[test]
fn the_second_occurrence_is_in_grace_only_on_the_local_clock() -> TestResult {
    let local = mountain(LOCAL)?;
    let fixed = mountain(OFFSET)?;
    let first = UNIX_EPOCH + Duration::from_secs(1_604_215_800); // 01:30 MDT
    let second = first + Duration::from_secs(3_600); // 01:30 MST
    let write = second + Duration::from_secs(10);
    let minute = first + Duration::from_secs(60);
    for (stamp, time, policy, in_grace) in [
        ("2020-11-01T01:30:00", minute, &local, false),
        ("2020-11-01T01:30:00", write, &local, true),
        ("2020-11-01T01:30:00-06:00", write, &fixed, false),
        ("2020-11-01T08:30:00Z", write, &fixed, true),
    ] {
        assert_eq!(
            stamp::last_write_stamped(stamp, time, policy)?,
            in_grace,
            "{stamp} at {time:?}"
        );
    }
    Ok(())
}

/// Checks that writes within the last minute of year 9999 still get their grace period.
#[test]
fn write_grace_applies_through_the_last_year() -> TestResult {
    let policy = utc(OFFSET)?;
    let stamp = "9999-12-31T23:59:30+00:00";
    let time = UNIX_EPOCH + Duration::from_secs(253_402_300_770);
    assert!(!stamp::last_write_stamped(
        stamp,
        time - Duration::from_secs(1),
        &policy
    )?);
    assert!(stamp::last_write_stamped(stamp, time, &policy)?);
    assert!(stamp::last_write_stamped(
        stamp,
        time + Duration::from_secs(1),
        &policy
    )?);
    let outside = UNIX_EPOCH + Duration::from_secs(i64::MAX.unsigned_abs());
    assert!(stamp::last_write_stamped(stamp, outside, &policy).is_err());
    Ok(())
}
