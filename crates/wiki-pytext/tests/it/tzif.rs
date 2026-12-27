//! Zone lookup, local clock changes and refusals of ambiguous or damaged TZif data.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt as _;

use proptest::prelude::*;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::TimeZone;
use wiki_pytext::time::ZoneInfoError;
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
const FIRST_SECOND: i64 = -62_135_596_800; // Start of year 1
const LAST_SECOND: i64 = 253_402_300_799; // End of year 9999

/// Writes a TZif header and its records, including out-of-range values for refusal cases.
fn block(version: u8, transitions: &[Transition], types: &[Local], names: &[u8]) -> Vec<u8> {
    let mut bytes = b"TZif".to_vec();
    bytes.push(version);
    bytes.extend([0; 15]);
    for count in [0, 0, 0, transitions.len(), types.len(), names.len()] {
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
    bytes
}

/// Writes a version 2 file with a UTC compatibility block and a 64-bit block.
fn tzif(transitions: &[Transition], types: &[Local], rule: &str) -> Vec<u8> {
    let mut bytes = block(b'2', &[], &[UTC], b"UTC\0");
    bytes.extend(block(b'2', transitions, types, b"EST\0EDT\0"));
    bytes.extend(format!("\n{rule}\n").bytes());
    bytes
}

/// Opens a zone from its own search path, independent of the host database.
fn zone(data: &[u8]) -> TestResult<TimeZone> {
    let folder = tempfile::tempdir()?;
    fs::write(folder.path().join("Zone"), data)?;
    Ok(TimeZone::load("Zone", &[folder.path().to_owned()])?)
}

/// Checks that the zone gives the expected local stamp and preserves the UTC instant.
fn check_stamp(zone: &TimeZone, seconds: i64, expected: &str) -> TestResult {
    let time = DateTime::from_unix_seconds(seconds, zone)?;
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
    let lookup = |key: &str| TimeZone::load(key, &folders);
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
    assert!(matches!(error, ZoneInfoError::Unusable { .. }));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000))?;
    // Root can still read the file.
    if fs::read(&file).is_err() {
        let error = lookup("Test/Zone").expect_err("no read permission");
        assert!(matches!(
            error,
            ZoneInfoError::Unreadable { path, source }
                if path == file && source.kind() == io::ErrorKind::PermissionDenied
        ));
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
fn local_stamps_use_the_offset_before_a_clock_change() -> TestResult {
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
        let time = DateTime::strptime(stamp, &local)?
            .expect("a local date")
            .assume_zone(&eastern);
        assert_eq!(time.strftime(&offset), expected, "{stamp}");
    }
    Ok(())
}

/// A new daylight rule can start without a clock change. Only the
/// following autumn has a repeated hour.
#[test]
fn a_rule_change_does_not_invent_a_repeated_hour() -> TestResult {
    let summer = (EST.0, 1, EDT.2);
    let zone = zone(&tzif(&[(FALL, 1)], &[summer, EST], EASTERN))?;
    let format = Format::new("%Y-%m-%dT%H:%M:%S")?;
    let offset = Format::new("%:z")?;
    for (time, expected) in [
        ("2020-11-01T01:00:00", "-05:00"),
        ("2020-11-01T01:30:00", "-05:00"),
        ("2021-11-07T01:30:00", "-04:00"),
    ] {
        let local = DateTime::strptime(time, &format)?.expect("a local date");
        assert_eq!(
            local.assume_zone(&zone).strftime(&offset),
            expected,
            "{time}"
        );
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
        assert!(
            DateTime::from_unix_seconds(instant, zone).is_err(),
            "{instant}"
        );
    }
    Ok(())
}

/// Checks that zones without a rule use the table, including before the epoch.
#[test]
fn the_first_type_applies_until_the_first_transition() -> TestResult {
    let data = block(0, &[(-1, 1), (SPRING, 0)], &[EST, EDT], b"EST\0EDT\0");
    let table = zone(&data)?;
    check_stamp(&table, -2, "1969-12-31T18:59:58-0500")?;
    check_stamp(&table, -1, "1969-12-31T19:59:59-0400")?;
    let fixed = zone(&tzif(&[], &[EST, EDT], ""))?;
    check_stamp(&fixed, JULY_2023, "2023-06-30T19:00:00-0500")?;
    Ok(())
}

/// Checks the range of offsets, the order of the clock changes and the calendar limit.
#[test]
fn unsupported_zones_fail_before_stamping() {
    for data in [
        tzif(&[], &[(86_400, 0, 0)], ""),
        tzif(&[], &[UTC], "EST24"),
        tzif(&[(FALL, 1), (SPRING, 0)], &[EST, EDT], ""),
        tzif(&[(SPRING, 1), (SPRING + 1, 0)], &[EST, EDT], ""),
        tzif(&[(LAST_SECOND, 1)], &[EST, EDT], ""),
    ] {
        assert!(zone(&data).is_err(), "{data:?}");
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
        let loaded = TimeZone::load("Zone", &[folder.path().to_owned()]);
        match loaded {
            Ok(zone) => {
                for seconds in [SPRING - 1, SPRING, FALL, JULY_2023] {
                    let local = DateTime::from_unix_seconds(seconds, &zone)?;
                    prop_assert_eq!(local.timestamp_micros(), Some(seconds * 1_000_000));
                }
            }
            Err(ZoneInfoError::Unusable { .. }) => {}
            Err(error) => return Err(error.into()),
        }
    }
}
