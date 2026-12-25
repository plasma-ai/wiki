//! Which stamp survives a merge and which writes count as edits.

use std::fs;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use test_case::test_case;
use wiki_core::clock;
use wiki_core::settings::TimestampPolicy;
use wiki_core::stamp;
use wiki_core::stamp::StampMoment;
use wiki_pytext::time::Format;
use wiki_pytext::time::TzInfo;

use crate::support::TestResult;

const LOCAL: &str = "%Y-%m-%dT%H:%M:%S";
const OFFSET: &str = "%Y-%m-%dT%H:%M:%S%:z";

/// Returns a policy using the given format in UTC.
fn utc(format: &str) -> TestResult<TimestampPolicy> {
    Ok(TimestampPolicy {
        format: Format::new(format)?,
        format_text: format.to_owned(),
        zone: TzInfo::UTC,
        zone_key: None,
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
        zone: TzInfo::zoneinfo("Mountain", &[folder.path().to_owned()])?,
        zone_key: Some("Mountain".to_owned()),
        ..utc(format)?
    })
}

/// Checks that the unpinned clock reads the wall clock to the second.
#[test]
fn an_unpinned_run_uses_the_current_second() -> TestResult {
    let before = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let instant = clock::now(None, &TzInfo::UTC);
    let after = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let micros = instant.timestamp_micros().expect("UTC has an offset");
    assert_eq!(micros % 1_000_000, 0);
    assert!((before..=after).contains(&u64::try_from(micros / 1_000_000)?));
    Ok(())
}

/// Checks that only a closed frontmatter block can supply or receive a stamp.
#[test]
fn a_stamp_in_prose_or_an_unclosed_block_is_ignored() -> TestResult {
    let page = "---\nupdated: '2026-01-01' # note\n---\nupdated: body\n";
    assert_eq!(
        stamp::updated_stamp(Some(page))?.as_deref(),
        Some("2026-01-01")
    );
    assert_eq!(stamp::updated_stamp(None)?, None);
    for text in ["updated: 2026-02-01\n", "---\nupdated: 2026-02-01\n"] {
        assert_eq!(stamp::updated_stamp(Some(text))?, None, "{text:?}");
        let (left, right) = stamp::settle_stamps("", text, page, &utc("%Y-%m-%d")?)?;
        assert_eq!(left, text);
        assert_eq!(right, page);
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
    // CPython's fused multiply-add on aarch64 rounds this write up to
    // the start of grace. Two separate roundings put it one microsecond early.
    let before = UNIX_EPOCH - Duration::new(1, 500);
    assert_eq!(
        stamp::last_write_stamped("1969-12-31T23:59:59Z", before, &policy)?,
        cfg!(target_arch = "aarch64")
    );
    Ok(())
}

/// Checks that a day stamp covers the whole local day, including the next UTC date.
#[test]
fn a_date_stamp_expires_at_local_midnight() -> TestResult {
    let policy = mountain("%Y-%m-%d")?;
    let midnight = UNIX_EPOCH + Duration::from_secs(1_577_948_400); // Jan 2, 07:00 UTC
    assert!(stamp::last_write_stamped(
        "2020-01-01",
        midnight - Duration::from_secs(1),
        &policy
    )?);
    assert!(!stamp::last_write_stamped("2020-01-01", midnight, &policy)?);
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

/// Checks that an exact match succeeds even when its grace would exceed year 9999.
#[test]
fn a_grace_period_can_overflow_the_last_year() -> TestResult {
    let policy = utc(OFFSET)?;
    let stamp = "9999-12-31T23:59:30+00:00";
    let time = UNIX_EPOCH + Duration::from_secs(253_402_300_770);
    assert!(!stamp::last_write_stamped(
        stamp,
        time - Duration::from_secs(1),
        &policy
    )?);
    assert!(stamp::last_write_stamped(stamp, time, &policy)?);
    assert!(stamp::last_write_stamped(stamp, time + Duration::from_secs(1), &policy).is_err());
    let outside = UNIX_EPOCH + Duration::from_secs(i64::MAX.unsigned_abs());
    assert!(stamp::last_write_stamped(stamp, outside, &policy).is_err());
    Ok(())
}

/// Checks that a merge over an empty base takes the earliest creation and latest update.
#[test]
fn offsets_can_reverse_the_order_on_the_clock() -> TestResult {
    let policy = utc(OFFSET)?;
    // 10:30 on our clock is 08:30 UTC, half an hour before their stamp.
    let ours = "---\r\ncreated: 2026-01-01T10:30:00+02:00\r\n\
        updated: >- # keep\r\n  2026-01-01T10:30:00+02:00\r\n---\r\nOurs.";
    let theirs = "---\ncreated: 2026-01-01T09:00:00Z\n\
        updated: 2026-01-01T09:00:00Z\n---\nTheirs.\n";
    let updated = "---\r\ncreated: 2026-01-01T10:30:00+02:00\r\n\
        updated: 2026-01-01T09:00:00Z # keep\r\n---\r\nOurs.";
    let created = "---\ncreated: 2026-01-01T10:30:00+02:00\n\
        updated: 2026-01-01T09:00:00Z\n---\nTheirs.\n";

    let (left, right) = stamp::settle_stamps("", ours, theirs, &policy)?;
    assert_eq!(left, updated);
    assert_eq!(right, created);

    let base = "---\ncreated: 2025-01-01T00:00:00Z\n---\n";
    let (left, right) = stamp::settle_stamps(base, ours, theirs, &policy)?;
    assert_eq!(left, updated);
    assert_eq!(right, theirs);
    Ok(())
}

/// Checks that a merge changes only the stamp, preserving marks, anchors and comments.
#[test_case("2026-01-01", "'2026-01-02'", "2026-01-02"; "theirs later")]
#[test_case("'2026-01-02'", "2026-01-01", "2026-01-02"; "ours later")]
#[test_case("'2026-01-02'", "2026-01-02", "2026-01-02"; "same date")]
#[test_case("'2026-01-02'", "'2026-01-02'", "'2026-01-02'"; "same spelling")]
fn competing_stamps_merge_despite_different_quotes(
    ours: &str,
    theirs: &str,
    expected: &str,
) -> TestResult {
    let page = |prefix: &str, stamp: &str| {
        format!(
            "---\n{prefix}name: page\ndesc: Keep \u{feff}this.\n\
             updated: &day {stamp} # keep\nwhen: *day\n---\n"
        )
    };
    let marks = "\u{feff}\u{feff}\u{feff}\n";
    let (left, right) =
        stamp::settle_stamps("", &page(marks, ours), &page("", theirs), &utc("%Y-%m-%d")?)?;
    assert_eq!(left, page(marks, expected));
    assert_eq!(right, page("", expected));
    Ok(())
}

/// Checks that a comment edit on a shared stamp stays a one-sided change for Git.
#[test]
fn a_comment_alone_keeps_the_original_quotes() -> TestResult {
    let base = "---\nupdated: '2026-01-01'\n---\n";
    let ours = "---\nupdated: '2026-01-01' # note\n---\n";
    let (left, right) = stamp::settle_stamps(base, ours, base, &utc("%Y-%m-%d")?)?;
    assert_eq!(left, ours);
    assert_eq!(right, base);
    Ok(())
}

/// Checks that an equal instant keeps our spelling on both sides.
#[test]
fn a_tie_keeps_our_offset_spelling() -> TestResult {
    let ours = "---\nupdated: 2026-01-01T10:00:00+0100\n---\nLeft";
    let theirs = "---\nupdated: 2026-01-01T09:00:00Z\n---\nRight";
    let (left, right) = stamp::settle_stamps("", ours, theirs, &utc(OFFSET)?)?;
    assert_eq!(left, ours);
    assert_eq!(right, "---\nupdated: 2026-01-01T10:00:00+0100\n---\nRight");
    Ok(())
}

/// Checks that an absent or invalid stamp leaves only its own key unsettled.
#[test_case(""; "missing update")]
#[test_case("updated: yesterday\n"; "invalid update")]
fn one_bad_stamp_does_not_block_the_other(update: &str) -> TestResult {
    let ours = format!("---\ncreated: 2026-01-02\n{update}---\nLeft");
    let theirs = "---\ncreated: 2026-01-01\nupdated: 2026-01-03\n---\nRight";
    let (left, right) = stamp::settle_stamps("", &ours, theirs, &utc("%Y-%m-%d")?)?;
    assert_eq!(left, format!("---\ncreated: 2026-01-01\n{update}---\nLeft"));
    assert_eq!(right, theirs);
    Ok(())
}

/// Checks that local stamps compare by wall time even across a skipped hour.
#[test]
fn a_later_local_time_can_be_an_earlier_instant() -> TestResult {
    let policy = mountain(LOCAL)?;
    let skipped = "2020-03-08T02:30:00";
    let Some(StampMoment::Zoned(time)) = stamp::stamp_instant(skipped, &policy) else {
        anyhow::bail!("a skipped time belongs to the wiki's zone");
    };
    assert_eq!(time.timestamp_micros(), Some(1_583_659_800_000_000)); // 09:30 UTC
    let ours = "---\nupdated: 2020-03-08T03:10:00\n---\nLeft"; // 09:10 UTC
    let theirs = format!("---\nupdated: {skipped}\n---\nRight");
    let (left, right) = stamp::settle_stamps("", ours, &theirs, &policy)?;
    assert_eq!(left, ours);
    assert_eq!(right, "---\nupdated: 2020-03-08T03:10:00\n---\nRight");
    Ok(())
}
