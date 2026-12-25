//! Zone lookup, local clock changes and refusals of ambiguous or damaged TZif data.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::TzInfo;
use wiki_pytext::time::ZoneInfoError;
use wiki_pytext::time::tzif::UnusableError;
use wiki_pytext::time::tzif::refusal;
use wiki_pytext::time::tzpath;

use crate::support::TestResult;

/// Seconds since the epoch and the index of the type in effect from then on.
type Transition = (i64, u8);

/// Seconds east of UTC, daylight byte and starting byte of the abbreviation.
type Local = (i32, u8, u8);

const UTC: Local = (0, 0, 0);
const EST: Local = (-18_000, 0, 0);
const EDT: Local = (-14_400, 1, 4);
const EASTERN: &str = "EST5EDT,M3.2.0,M11.1.0";
const SPRING: i64 = 1_583_650_800; // 2020-03-08 07:00 UTC
const FALL: i64 = 1_604_210_400; // 2020-11-01 06:00 UTC
const SEASON: &[Transition] = &[(SPRING, 1), (FALL, 0)];
const JULY_2023: i64 = 1_688_169_600; // 2023-07-01 00:00 UTC
const DAY: i64 = 86_400;
const FIRST_SECOND: i64 = -62_135_596_800; // Start of year 1
const LAST_SECOND: i64 = 253_402_300_799; // End of year 9999
const FIRST_TRANSITION: i64 = i64::MIN + LAST_SECOND + 1;
const LAST_TRANSITION: i64 = 240_779_426_400; // 9599-12-30 22:00 UTC

/// Writes a TZif header and its records, including out-of-range values for refusal cases.
fn block(
    version: u8,
    transitions: &[Transition],
    types: &[Local],
    names: &[u8],
    standard: &[u8],
    ut: &[u8],
) -> Vec<u8> {
    let mut bytes = b"TZif".to_vec();
    bytes.push(version);
    bytes.extend([0; 15]);
    for count in [
        ut.len(),
        standard.len(),
        0,
        transitions.len(),
        types.len(),
        names.len(),
    ] {
        bytes.extend(u32::try_from(count).expect("a count fits").to_be_bytes());
    }
    for &(instant, _) in transitions {
        if version == 0 {
            bytes.extend(
                i32::try_from(instant)
                    .expect("a version 1 time fits")
                    .to_be_bytes(),
            );
        } else {
            bytes.extend(instant.to_be_bytes());
        }
    }
    bytes.extend(transitions.iter().map(|&(_, index)| index));
    for &(offset, daylight, start) in types {
        bytes.extend(offset.to_be_bytes());
        bytes.extend([daylight, start]);
    }
    bytes.extend(names);
    bytes.extend(standard);
    bytes.extend(ut);
    bytes
}

/// Writes a version 2 file with a UTC compatibility block and a 64-bit block.
fn tzif(transitions: &[Transition], types: &[Local], rule: &str) -> Vec<u8> {
    let mut bytes = block(b'2', &[], &[UTC], b"UTC\0", &[], &[]);
    bytes.extend(block(b'2', transitions, types, b"EST\0EDT\0", &[], &[]));
    bytes.extend(format!("\n{rule}\n").bytes());
    bytes
}

/// Opens a zone from its own search path, independent of the host database.
fn zone(data: &[u8]) -> TestResult<TzInfo> {
    let folder = tempfile::tempdir()?;
    fs::write(folder.path().join("Zone"), data)?;
    Ok(TzInfo::zoneinfo("Zone", &[folder.path().to_owned()])?)
}

/// Checks that the zone gives the expected local stamp and preserves the UTC instant.
fn check_stamp(zone: &TzInfo, seconds: i64, expected: &str) -> TestResult {
    let time = DateTime::fromtimestamp(seconds, zone)?;
    let stamp = time.strftime(&Format::new("%Y-%m-%dT%H:%M:%S%z")?);
    assert_eq!(stamp, expected, "{seconds}");
    assert_eq!(
        time.timestamp_micros(),
        Some(seconds * 1_000_000),
        "{stamp}"
    );
    Ok(())
}

/// Checks that TZDIR names one folder even with a colon, and the first file wins.
#[test]
fn lookup_distinguishes_missing_and_unusable_zones() -> TestResult {
    let root = tempfile::tempdir()?;
    let first = root.path().join("first:zones");
    let second = root.path().join("second");
    fs::create_dir_all(first.join("Test"))?;
    fs::create_dir_all(second.join("Test"))?;
    fs::write(second.join("Test/Zone"), tzif(&[], &[UTC], ""))?;
    assert_eq!(tzpath(Some(OsStr::new(""))), tzpath(None));
    let mut folders = tzpath(Some(first.as_os_str()));
    folders.push(second);
    let lookup = |key: &str| TzInfo::zoneinfo(key, &folders);
    check_stamp(&lookup("Test/Zone")?, 0, "1970-01-01T00:00:00+0000")?;
    for key in ["/abs", "Test//Zone", "Test/./Zone", "../second/Test/Zone"] {
        assert!(
            matches!(lookup(key), Err(ZoneInfoError::InvalidKey { .. })),
            "{key}"
        );
    }
    for key in ["Test", "Absent", &"A".repeat(300)] {
        let error = lookup(key).expect_err("no regular file");
        assert!(matches!(error, ZoneInfoError::NotFound { .. }), "{key}");
        assert_eq!(error.reason(), None);
    }

    let file = first.join("Test/Zone");
    fs::write(&file, b"TZif")?;
    let error = lookup("Test/Zone").expect_err("cut short");
    assert_eq!(error.reason().as_deref(), Some("it is cut short"));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000))?;
    // Root can still read the file.
    if fs::read(&file).is_err() {
        let error = lookup("Test/Zone").expect_err("no read permission");
        assert!(matches!(error, ZoneInfoError::Unreadable { .. }));
        assert_eq!(
            error.reason().as_deref(),
            Some("it cannot be read: Permission denied")
        );
    }
    Ok(())
}

/// Checks that UTC follows both transitions and the rule in years past the table.
#[test]
fn the_clock_changes_at_the_transition_second() -> TestResult {
    let eastern = zone(&tzif(SEASON, &[EST, EDT], EASTERN))?;
    for (instant, expected) in [
        (SPRING - 1, "2020-03-08T01:59:59-0500"),
        (SPRING, "2020-03-08T03:00:00-0400"),
        (FALL - 1, "2020-11-01T01:59:59-0400"),
        (FALL, "2020-11-01T01:00:00-0500"),
        (JULY_2023, "2023-06-30T20:00:00-0400"),
        (LAST_SECOND, "9999-12-31T18:59:59-0500"),
    ] {
        check_stamp(&eastern, instant, expected)?;
    }
    Ok(())
}

/// Checks that skipped and repeated local times use the offset before the change.
#[test]
fn local_stamps_use_fold_zero_for_transitions_and_rules() -> TestResult {
    let eastern = zone(&tzif(SEASON, &[EST, EDT], EASTERN))?;
    let local = Format::new("%Y-%m-%dT%H:%M:%S")?;
    let offset = Format::new("%:z")?;
    for (stamp, expected) in [
        ("2020-03-08T02:30:00", "-05:00"),
        ("2020-03-08T03:00:00", "-04:00"),
        ("2020-11-01T01:30:00", "-04:00"),
        ("2020-11-01T02:00:00", "-05:00"),
        ("2033-03-13T02:30:00", "-05:00"),
        ("2033-11-06T01:30:00", "-04:00"),
    ] {
        let time = DateTime::strptime(stamp, &local)?.replace_tzinfo(&eastern);
        assert_eq!(time.strftime(&offset), expected, "{stamp}");
    }
    Ok(())
}

/// Checks that both the UTC and the local year must fit, even at the final second.
#[test]
fn either_year_can_overflow() -> TestResult {
    let east = zone(&tzif(&[], &[(20_700, 0, 0)], ""))?;
    let west = zone(&tzif(&[], &[(-3_600, 0, 0)], ""))?;
    check_stamp(&east, FIRST_SECOND, "0001-01-01T05:45:00+0545")?;
    check_stamp(&west, LAST_SECOND, "9999-12-31T22:59:59-0100")?;
    for (zone, instant) in [
        (&east, i64::MIN),
        (&east, FIRST_SECOND - 1),
        (&west, FIRST_SECOND),
        (&east, LAST_SECOND),
        (&west, LAST_SECOND + 1),
        (&west, i64::MAX),
    ] {
        assert!(DateTime::fromtimestamp(instant, zone).is_err(), "{instant}");
    }
    Ok(())
}

/// Checks that a version 1 file uses signed 32-bit times and the last type without changes.
#[test]
fn a_single_block_needs_no_footer() -> TestResult {
    let old = block(
        0,
        &[(-1, 1), (SPRING, 0)],
        &[EST, EDT],
        b"EST\0EDT\0",
        &[],
        &[],
    );
    check_stamp(&zone(&old)?, -1, "1969-12-31T19:59:59-0400")?;
    let types = [(3_600, 1, 0), (7_200, 1, 0)];
    for data in [
        block(0, &[], &types, b"ABC\0", &[], &[]),
        tzif(&[], &types, ""),
    ] {
        check_stamp(&zone(&data)?, 0, "1970-01-01T02:00:00+0200")?;
    }
    Ok(())
}

/// Checks that each header's version controls whether the footer can be used.
#[test]
fn a_version_digit_is_distinct_from_a_zero_byte() -> TestResult {
    // The compatibility block occupies a 44-byte header, a six-byte type and four name bytes.
    let second = 44 + 6 + 4;
    for (first, later, expected) in [
        (b'x', b'2', UnusableError::NoData),
        (b'2', b'x', UnusableError::NoData),
        (b'1', b'2', UnusableError::VersionOne),
        (b'2', 0, UnusableError::VersionBelow),
        (b'2', b'0', UnusableError::VersionBelow),
        (b'2', b'1', UnusableError::VersionBelow),
    ] {
        let mut data = tzif(SEASON, &[EST, EDT], EASTERN);
        data[4] = first;
        data[second + 4] = later;
        assert_eq!(refusal(&data), Some(expected), "{first} {later}");
    }
    for (first, later, rule, expected) in [
        (b'0', b'2', EASTERN, "2023-06-30T20:00:00-0400"),
        (b'9', b'1', "", "2023-06-30T19:00:00-0500"),
    ] {
        let mut data = tzif(SEASON, &[EST, EDT], rule);
        data[4] = first;
        data[second + 4] = later;
        check_stamp(&zone(&data)?, JULY_2023, expected)?;
    }
    Ok(())
}

/// Checks that every proper prefix of a zone is distinguished from a malformed record.
#[test]
fn truncation_reports_the_missing_block_or_footer() {
    let data = tzif(SEASON, &[EST, EDT], EASTERN);
    assert_eq!(refusal(&[]), Some(UnusableError::NoData));
    assert_eq!(refusal(b"not a zone"), Some(UnusableError::NoData));
    let footer = data.len() - EASTERN.len() - 2;
    for length in 1..data.len() {
        let reason = if length <= footer {
            UnusableError::Short
        } else {
            UnusableError::Footer
        };
        assert_eq!(refusal(&data[..length]), Some(reason), "{length}");
    }
    let mut broken = data;
    broken[footer] = b' ';
    assert_eq!(refusal(&broken), Some(UnusableError::Footer));
}

/// Checks that type and indicator counts, values and pairings agree.
#[test]
fn a_zone_must_reference_existing_types_with_consistent_indicators() {
    assert_eq!(
        refusal(&tzif(SEASON, &[EST], "")),
        Some(UnusableError::Malformed)
    );
    let indicators =
        |standard: &[u8], ut: &[u8]| refusal(&block(0, &[], &[UTC], b"UTC\0", standard, ut));
    assert_eq!(indicators(&[1], &[1]), None);
    for (standard, ut) in [
        (&[][..], &[0, 0][..]),
        (&[2], &[]),
        (&[0], &[1]),
        (&[], &[1]),
    ] {
        assert_eq!(
            indicators(standard, ut),
            Some(UnusableError::Malformed),
            "{standard:?} {ut:?}"
        );
    }
}

/// Checks that a name starts on a UTF-8 boundary and ends within the first 256 bytes.
#[test]
fn abbreviations_are_short_nul_terminated_strings() {
    let names = |start, text: &[u8]| refusal(&block(0, &[], &[(0, 0, start)], text, &[], &[]));
    assert_eq!(names(2, "éUTC\0".as_bytes()), None);
    assert_eq!(
        names(1, "éUTC\0".as_bytes()),
        Some(UnusableError::Malformed)
    );
    assert_eq!(names(0, b"\xffUTC\0"), Some(UnusableError::Malformed));
    assert_eq!(names(0, b"UTC"), Some(UnusableError::Malformed));
    for (length, expected) in [(255, None), (256, Some(UnusableError::Malformed))] {
        let text = format!("{}\0", "U".repeat(length));
        assert_eq!(names(0, text.as_bytes()), expected);
    }
}

/// Checks that a transition cannot overflow arithmetic or alter a repeated calendar cycle.
#[test]
fn transition_limits_are_inclusive() -> TestResult {
    let first = |time| {
        tzif(
            &[(time, 1), (0, 2)],
            &[UTC, (7_200, 0, 0), (3_600, 0, 0)],
            "",
        )
    };
    let last = |time| tzif(&[(time, 1)], &[UTC, (-3_600, 0, 0)], "");
    check_stamp(
        &zone(&first(FIRST_TRANSITION))?,
        -1_800,
        "1970-01-01T01:30:00+0200",
    )?;
    check_stamp(
        &zone(&last(LAST_TRANSITION))?,
        LAST_SECOND,
        "9999-12-31T22:59:59-0100",
    )?;
    assert_eq!(
        refusal(&first(FIRST_TRANSITION - 1)),
        Some(UnusableError::Early)
    );
    assert_eq!(refusal(&first(i64::MIN)), Some(UnusableError::Early));
    assert_eq!(
        refusal(&last(LAST_TRANSITION + 1)),
        Some(UnusableError::Late)
    );
    Ok(())
}

/// Checks that a daylight rule can cross New Year at the transition limits.
#[test]
fn the_next_years_rule_respects_the_transition_limits() -> TestResult {
    // At UTC+04:00, J4 at 02:00 is January 3 at 22:00 UTC, exactly four
    // days after the latest permitted transition.
    let standard = (14_400, 0, 0);
    let rule = "EST-4EDT,J4,J200";
    for (last, expected) in [
        (i64::MIN, Some(UnusableError::Early)),
        (FIRST_TRANSITION, None),
        (LAST_TRANSITION - 1, None),
        (LAST_TRANSITION, Some(UnusableError::RuleNear)),
        (LAST_TRANSITION + 1, Some(UnusableError::Late)),
        (i64::MAX, Some(UnusableError::Late)),
    ] {
        let file = tzif(&[(last, 0)], &[standard], rule);
        assert_eq!(refusal(&file), expected, "{last}");
        if expected.is_none() {
            check_stamp(
                &zone(&file)?,
                LAST_SECOND - i64::from(standard.0),
                "9999-12-31T23:59:59+0400",
            )?;
        }
    }
    Ok(())
}

/// Checks that a type stays strictly within one day of UTC.
#[test]
fn offsets_stop_one_second_short_of_a_day() -> TestResult {
    let fixed = |offset| tzif(&[], &[(offset, 0, 0)], "");
    check_stamp(&zone(&fixed(86_399))?, 0, "1970-01-01T23:59:59+235959")?;
    for offset in [86_400, -86_400, i32::MIN] {
        assert_eq!(
            refusal(&fixed(offset)),
            Some(UnusableError::Offset),
            "{offset}"
        );
    }
    Ok(())
}

/// Checks that adjacent changes agree on every wall time, down to a one-second overlap.
#[test_case([0, 3_600, 0], 0, UnusableError::SkippedAndRepeated; "immediate reversal")]
#[test_case([0, 3_600, 0], 3_599, UnusableError::SkippedAndRepeated; "skip then repeat")]
#[test_case([3_600, 0, 3_600], 1, UnusableError::SkippedAndRepeated; "repeat then skip")]
#[test_case([0, 7_200, -7_200], 600, UnusableError::SetBack; "lower wall out of order")]
#[test_case([36_000, 0, 3_600], 600, UnusableError::SetBack; "upper wall out of order")]
#[test_case([7_200, 3_600, 0], 3_600, UnusableError::SetBacks; "setbacks meet")]
#[test_case([7_200, 3_600, 0], 7_199, UnusableError::SetBacks; "setbacks overlap")]
fn conflicting_wall_times_are_refused(offsets: [i32; 3], gap: i64, reason: UnusableError) {
    let types = offsets.map(|offset| (offset, 0, 0));
    let file = tzif(&[(0, 1), (gap, 2)], &types, "");
    assert_eq!(refusal(&file), Some(reason));
}

/// Checks that simultaneous advances and disjoint repeated hours still give a stamp.
#[test_case([0, 3_600, 7_200], 0, "1970-01-01T02:00:00+0200"; "last of two simultaneous changes")]
#[test_case([7_200, 3_600, 0], 7_200, "1970-01-01T01:00:00+0100"; "disjoint setbacks")]
#[test_case([0, 3_600, 0], 3_600, "1970-01-01T01:00:00+0100"; "skip meets repeat")]
fn adjacent_changes_can_touch(offsets: [i32; 3], gap: i64, stamp: &str) -> TestResult {
    let types = offsets.map(|offset| (offset, 0, 0));
    let file = tzif(&[(0, 1), (gap, 2)], &types, "");
    check_stamp(&zone(&file)?, 0, stamp)
}

/// Checks that a daylight first type is ambiguous only with a different standard offset.
#[test]
fn before_the_first_transition_all_daylight_types_are_allowed() -> TestResult {
    let file = |flag| tzif(&[(0, 1)], &[(3_600, 1, 0), (7_200, flag, 4)], "");
    assert_eq!(refusal(&file(0)), Some(UnusableError::DaylightFirst));
    let daylight = zone(&file(1))?;
    check_stamp(&daylight, -1, "1970-01-01T00:59:59+0100")?;
    check_stamp(&daylight, 0, "1970-01-01T02:00:00+0200")
}

/// Checks that only the applicable neighboring standard time bounds a daylight shift.
#[test]
fn a_daylight_shift_must_be_less_than_a_day() -> TestResult {
    let start = 30 * DAY;
    let end = 60 * DAY;
    let changes = [(0, 0), (start, 1), (end, 2)];
    let west = (-7_200, 0, 0);
    let file = tzif(&changes, &[west, (79_199, 1, 4), west], "");
    check_stamp(&zone(&file)?, start, "1970-01-31T21:59:59+215959")?;
    let east = (43_200, 1, 4);
    let far_west = (-43_200, 0, 0);
    for types in [
        [west, (79_200, 1, 4), west],
        [(43_200, 0, 0), east, far_west],
    ] {
        let file = tzif(&changes, &types, "");
        assert_eq!(
            refusal(&file),
            Some(UnusableError::DaylightDay),
            "{types:?}"
        );
    }

    // The same difference at the first transition, or to another daylight type, is valid.
    for file in [
        tzif(&[(start, 1), (end, 0)], &[far_west, east], ""),
        tzif(
            &[(0, 2), (start, 1), (end, 2)],
            &[UTC, east, (-43_200, 1, 4)],
            "",
        ),
        tzif(
            &[(0, 1), (start, 2), (end, 0)],
            &[far_west, (-39_600, 1, 4), east],
            "",
        ),
    ] {
        check_stamp(&zone(&file)?, start, "1970-01-31T12:00:00+1200")?;
    }
    Ok(())
}

/// Checks that the local offset survives a date-line crossing between two summers.
#[test]
fn daylight_uses_the_standard_time_after_crossing_the_date_line() -> TestResult {
    let file = tzif(
        &[
            (0, 1),
            (30 * DAY, 0),
            (60 * DAY, 1),
            (90 * DAY, 2),
            (120 * DAY, 3),
            (150 * DAY, 2),
        ],
        &[
            (-39_600, 0, 0),
            (-36_000, 1, 4),
            (46_800, 0, 0),
            (50_400, 1, 4),
        ],
        "",
    );
    check_stamp(&zone(&file)?, 120 * DAY, "1970-05-01T14:00:00+1400")
}

/// Checks that a final change to daylight time needs no following transition.
#[test_case(&[UTC, (3_600, 1, 4), (3_600, 0, 0)], 2, 1, "1970-02-01T01:00:00+0100"; "same offset")]
#[test_case(&[UTC, (3_600, 1, 4), UTC], 2, 1, "1970-02-01T01:00:00+0100"; "new offset")]
#[test_case(&[UTC, (3_600, 1, 4), (7_200, 1, 4), UTC], 1, 2, "1970-02-01T02:00:00+0200"; "two daylight types")]
#[test_case(&[UTC, (3_600, 0, 0), (3_600, 1, 4)], 1, 2, "1970-02-01T01:00:00+0100"; "last type")]
fn daylight_can_be_the_last_transition(
    types: &[Local],
    from: u8,
    to: u8,
    expected: &str,
) -> TestResult {
    let file = tzif(&[(0, from), (30 * DAY, to)], types, "");
    check_stamp(&zone(&file)?, 31 * DAY, expected)
}

/// Checks that a footer alone supplies both standard and daylight time.
#[test_case(EASTERN, "2023-06-30T20:00:00-0400"; "default daylight shift")]
#[test_case("<+0330>-3:30", "2023-07-01T03:30:00+0330"; "quoted name")]
#[test_case("<-03>+3<-02>,M3.5.0/-2,M10.5.0/-1", "2023-06-30T22:00:00-0200"; "signed times")]
#[test_case("IST-1GMT0,M10.5.0,M3.5.0/1", "2023-07-01T01:00:00+0100"; "negative daylight shift")]
#[test_case("XYZ5ABC4:30:15,J100/1:30:45,J200", "2023-06-30T19:29:45-043015"; "seconds")]
fn rules_apply_without_a_transition_table(rule: &str, stamp: &str) -> TestResult {
    check_stamp(&zone(&tzif(&[], &[UTC], rule))?, JULY_2023, stamp)
}

/// Checks that each component of a footer must fit the POSIX grammar.
#[test]
fn incomplete_or_out_of_range_rules_are_invalid() {
    for rule in [
        "UTC",
        "UT0",
        "<UT>0",
        "<UTC0",
        &format!("{}0", "U".repeat(256)),
        "UTC25",
        "UTC5:6",
        "UTC5:60",
        "UTC5:30:",
        "UTC0 ",
        "EST5EDT",
        "EST5EDT4",
        "EST5EDT,M3.2.0",
        "EST5EDT,M3.2.0,",
        "EST5EDT,M3.2.0,M11.1.0x",
    ] {
        assert_eq!(
            refusal(&tzif(&[], &[UTC], rule)),
            Some(UnusableError::Footer),
            "{rule}"
        );
    }
    for date in [
        "J0",
        "J366",
        "366",
        "M13.1.0",
        "M3.0.0",
        "M3.6.0",
        "M3.2.7",
        "M3.2",
        "X3",
        "M3.2.0/168",
        "M3.2.0/",
    ] {
        let rule = format!("EST5EDT,{date},M11.1.0");
        assert_eq!(
            refusal(&tzif(&[], &[UTC], &rule)),
            Some(UnusableError::Footer),
            "{date}"
        );
    }
}

/// Checks that disagreement includes the abbreviation and the exact daylight byte.
#[test]
fn the_footer_must_match_the_last_type_at_the_transition() {
    for last in [(-14_400, 1, 0), (-14_400, 2, 4), (-14_401, 1, 4)] {
        let file = tzif(&[(SPRING, 1)], &[EST, last], EASTERN);
        assert_eq!(refusal(&file), Some(UnusableError::Disagrees), "{last:?}");
    }
    let file = tzif(&[(SPRING, 1)], &[EST, EDT], EASTERN);
    assert_eq!(refusal(&file), None);
}

/// Checks that week five means the last matching weekday, including in December.
#[test]
fn last_week_rules_match_the_transition_table() -> TestResult {
    let new_year = [(1_577_836_800, 0)]; // 2020-01-01 00:00 UTC
    let file = tzif(&new_year, &[(3_600, 0, 0)], "EST-1EDT,M3.5.0,M10.5.0/3");
    check_stamp(&zone(&file)?, 1_585_443_600, "2020-03-29T03:00:00+0200")?;
    let december = tzif(&new_year, &[EST], "EST5EDT,M3.2.0,M12.5.0");
    assert_eq!(refusal(&december), Some(UnusableError::RuleMargin));
    Ok(())
}

/// Checks that the date of the first rule change depends on the year of the last transition.
#[test]
fn the_footer_can_follow_transitions_before_the_epoch() -> TestResult {
    // A summer before the earliest supported year is read at the start of that year.
    let file = tzif(&[(-377_721_014_400, 0)], &[EST, EDT], EASTERN);
    check_stamp(&zone(&file)?, 1_593_604_800, "2020-07-01T08:00:00-0400")?;
    let march_1960 = -309_657_600;
    assert_eq!(
        refusal(&tzif(&[(march_1960, 0)], &[EST], EASTERN)),
        Some(UnusableError::RuleNear)
    );
    Ok(())
}

/// Checks that the next rule change must be more than four days after the last transition.
#[test]
fn the_rule_must_start_clear_of_the_transition_table() -> TestResult {
    let last = |gap| tzif(&[(FALL - gap, 1)], &[EST, EDT], EASTERN);
    assert_eq!(refusal(&last(4 * DAY)), Some(UnusableError::RuleNear));
    let zone = zone(&last(4 * DAY + 1))?;
    check_stamp(&zone, FALL - 1, "2020-11-01T01:59:59-0400")?;
    check_stamp(&zone, FALL, "2020-11-01T01:00:00-0500")
}

/// Checks that the margin at either year end and between rule dates is strict.
#[test_case("J4/0,J200", "J4/0:00:01,J200", 1_578_182_400, "2020-01-05T01:00:00+0100"; "start")]
#[test_case("J100,J361/24", "J100,J361/23:59:59", 1_608_984_000, "2020-12-26T13:00:00+0100"; "end")]
#[test_case("J100/0,J104/0", "J100/0,J104/0:00:01", 1_586_649_600, "2020-04-12T01:00:00+0100"; "between")]
#[test_case("M3.2.0,M12.4.0/0", "M3.2.0,M12.4.0/-0:00:01", 1_608_984_000, "2020-12-26T13:00:00+0100"; "week four")]
fn one_second_can_put_a_rule_outside_the_margin(
    refused: &str,
    valid: &str,
    instant: i64,
    stamp: &str,
) -> TestResult {
    let file = |dates| tzif(&[], &[UTC], &format!("ABC0XYZ,{dates}"));
    assert_eq!(refusal(&file(refused)), Some(UnusableError::RuleMargin));
    check_stamp(&zone(&file(valid))?, instant, stamp)
}

/// Checks that the rule is judged across years where the same dates can change order.
#[test_case("EST5EDT,M1.1.0,M11.1.0"; "January")]
#[test_case("EST5EDT,M3.2.0,M3.3.0"; "neighboring weeks")]
#[test_case("ABC0XYZ,J56/-1,M2.5.3"; "February in leap years")]
fn rule_dates_must_stay_apart_in_every_year(rule: &str) {
    assert_eq!(
        refusal(&tzif(&[], &[UTC], rule)),
        Some(UnusableError::RuleMargin)
    );
}

/// Checks that year-long rules report their date fault even across New Year.
#[test_case(1_622_505_600, -14_400, "EST5EDT,0,365", UnusableError::RuleDay; "short year")]
#[test_case(1_622_505_600, -14_400, "EST3EDT4,0/0,J365/23", UnusableError::RuleDay; "west")]
#[test_case(1_583_452_800, 3_600, "EST-2EDT-1,0/0,J365/23", UnusableError::RuleDay; "east")]
#[test_case(1_924_988_400, 0, "EST-1EDT0,0/0,J365/23", UnusableError::RuleDay; "last hour")]
#[test_case(1_583_452_800, 0, "EST-1EDT0,0/0,J200", UnusableError::RuleDay; "ends in summer")]
#[test_case(1_583_452_800, 7_200, "EST-1EDT-2,J1/0,J365/26", UnusableError::RuleMargin; "ends next year")]
fn year_boundaries_are_checked_at_the_last_transition(
    instant: i64,
    offset: i32,
    rule: &str,
    reason: UnusableError,
) {
    let file = tzif(&[(instant, 1)], &[UTC, (offset, 1, 4)], rule);
    assert_eq!(refusal(&file), Some(reason));
}

/// Checks that a rule's offsets, agreement, dates and daylight shift fail in order.
#[test]
fn the_first_rule_fault_wins() {
    let winter = [(FALL, 0)];
    for (changes, rule, expected) in [
        (&winter[..], "ABC-24", UnusableError::RuleOffset),
        (&[], "ABC-23XYZ,M3.2.0,M11.1.0", UnusableError::RuleOffset),
        (&winter, "CET-1CEST,100,M10.5.0", UnusableError::Disagrees),
        (&[], "ABC0XYZ,J59,100", UnusableError::RuleJ59),
        (&[], "ABC0XYZ,100,J59", UnusableError::RuleDay),
        (&[], "ABC0XYZ,M3.2.0,J59", UnusableError::RuleJ59),
        (&[], "ABC12XYZ-12,100,M11.1.0", UnusableError::RuleDay),
        (&[], "ABC12XYZ-12,J59,M11.1.0", UnusableError::RuleJ59),
        (&[], "ABC12XYZ-12,M1.1.0,M11.1.0", UnusableError::RuleApart),
    ] {
        assert_eq!(
            refusal(&tzif(changes, &[EST], rule)),
            Some(expected),
            "{rule}"
        );
    }
}

/// Checks that rule errors precede ordering, range, wall and daylight errors.
#[test]
fn the_first_transition_fault_wins() {
    let early = FIRST_TRANSITION - 1;
    let late = LAST_TRANSITION + 1;
    let descending = [(FALL + 1, 0), (FALL, 0)];
    let late_pair = [(late + 1, 0), (late, 0)];
    let close = [(0, 1), (600, 2)];
    let daylight_first = [(3_600, 1, 4), UTC, (-7_200, 0, 0)];
    let setbacks = [(7_200, 0, 0), (3_600, 0, 0), UTC];
    let long_shift = [(-7_200, 0, 0), (79_200, 1, 4), (-36_000, 0, 0)];
    let overlap = [(0, 0), (30 * DAY, 1), (60 * DAY, 0), (60 * DAY + 600, 2)];
    let near_rule = [(0, 0), (30 * DAY, 1), (1_617_840_000, 0)]; // Two days before J100 in 2021.
    for (changes, types, rule, expected) in [
        (
            &descending[..],
            &[EST][..],
            "EST5EDT,M3.2.0,M3.3.0",
            UnusableError::RuleMargin,
        ),
        (&descending, &[EST], "", UnusableError::Descending),
        (&late_pair, &[UTC], "", UnusableError::Descending),
        (&[(early, 0), (late, 0)], &[UTC], "", UnusableError::Late),
        (&[(early, 1)], &daylight_first, "", UnusableError::Early),
        (&close, &daylight_first, "", UnusableError::DaylightFirst),
        (&close, &setbacks, "", UnusableError::SetBack),
        (&overlap, &long_shift, "", UnusableError::SetBack),
        (
            &near_rule,
            &long_shift,
            "EST2EDT,J100/0,J200/0",
            UnusableError::DaylightDay,
        ),
    ] {
        let file = tzif(changes, types, rule);
        assert_eq!(refusal(&file), Some(expected), "{changes:?} {types:?}");
    }
}

proptest! {
    /// Checks that mutated files either explain their refusal or preserve UTC instants.
    #[test]
    fn a_damaged_zone_cannot_change_the_instant(
        edits in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..4),
        cut in prop::option::weighted(0.2, any::<prop::sample::Index>()),
    ) {
        let mut data = tzif(SEASON, &[EST, EDT], EASTERN);
        for (position, byte) in edits {
            let at = position.index(data.len());
            data[at] = byte;
        }
        if let Some(cut) = cut {
            data.truncate(cut.index(data.len()));
        }
        let folder = tempfile::tempdir()?;
        fs::write(folder.path().join("Zone"), &data)?;
        let loaded = TzInfo::zoneinfo("Zone", &[folder.path().to_owned()]);
        match loaded {
            Ok(zone) => {
                prop_assert_eq!(refusal(&data), None);
                for seconds in [SPRING - 1, SPRING, FALL, JULY_2023] {
                    let local = DateTime::fromtimestamp(seconds, &zone)?;
                    prop_assert_eq!(local.timestamp_micros(), Some(seconds * 1_000_000));
                }
            }
            Err(ZoneInfoError::Unusable { reason, .. }) => prop_assert_eq!(refusal(&data), Some(reason)),
            Err(ZoneInfoError::Unparsed { .. }) => prop_assert_eq!(refusal(&data), None),
            Err(error) => return Err(error.into()),
        }
    }
}
