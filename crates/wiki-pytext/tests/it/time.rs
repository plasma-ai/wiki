//! Tests for timestamps: what the function differential cannot show.
//!
//! The differential holds `strftime`, `strptime` and the pattern `strptime`
//! reads by to Python on drawn cases, under the search path of the harness's
//! environment, so these tests pin the rest: how the search path is read
//! from its variable, which directive a format that v1 does not take names,
//! the offsets and the keys at their edges, the first and the last instant
//! Python holds, how `zoneinfo` reads a zone file no IANA key names, both
//! sides of the size limit of a format's pattern, that no format and no
//! text panics, and what the Rust shape adds, a format shared between
//! threads. Each answer of Python's is CPython 3.14.6's.

use std::error::Error;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::thread;

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::time;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::InvalidFormatError;
use wiki_pytext::time::StrptimeError;
use wiki_pytext::time::TzInfo;
use wiki_pytext::time::ZoneInfoError;

use crate::support::TestResult;

/// The format a zone's stamps are written in, v1's default.
const STAMP: &str = "%Y-%m-%dT%H:%M:%S%z";

/// The first instant Python's `datetime` holds, 0001-01-01 at midnight UTC.
const FIRST_INSTANT: i64 = -62_135_596_800;

/// The last instant Python's `datetime` holds, the last second of 9999 UTC.
const LAST_INSTANT: i64 = 253_402_300_799;

/// The instant of the one transition of a drawn zone file.
const TRANSITION: i64 = 1_000_000_000;

/// The parts a drawn format is written from: each directive, and literal
/// text with what `re` takes for syntax, white space and an apostrophe.
const FORMAT_PARTS: &[&str] = &[
    "%Y", "%m", "%d", "%H", "%M", "%S", "%z", "%%", "-", ":", "T", "Z", " ", "\u{3000}", "'", "(",
    "\\", "5",
];

/// The parts a drawn text is written from: digits of two scripts, the
/// characters of an offset, and white space.
const TEXT_PARTS: &[&str] = &[
    "0", "1", "2", "5", "9", "\u{665}", "+", "-", ":", ".", "Z", "T", " ", "\u{3000}", "'",
    "\u{2bc}", "(",
];

/// Checks that the search path is read from `PYTHONTZPATH` as `zoneinfo`
/// reads it: split at each colon, each relative folder left out, and the
/// interpreter's own path where the variable is not set.
#[test_case(None, &["/usr/share/zoneinfo", "/usr/lib/zoneinfo", "/usr/share/lib/zoneinfo", "/etc/zoneinfo"]; "not set")]
#[test_case(Some(""), &[]; "empty")]
#[test_case(Some("/a::zones:/b/c"), &["/a", "/b/c"]; "relative and empty folders")]
fn the_search_path_is_read_as_zoneinfo_reads_it(variable: Option<&str>, folders: &[&str]) {
    let expected: Vec<PathBuf> = folders.iter().map(PathBuf::from).collect();
    assert_eq!(time::tzpath(variable.map(OsStr::new)), expected);
}

/// Checks that a format v1 does not take names the first `%` that opens no
/// directive of the eight, with what follows it, as v1's own check names it.
#[test_case("%Y-%j-%q", "%j"; "another directive")]
#[test_case("%Y%", "%"; "a percent sign at the end")]
#[test_case("%%%", "%"; "a percent sign after a doubled one")]
#[test_case("%\n", "%\n"; "a line break")]
fn a_format_v1_does_not_take_names_its_directive(text: &str, directive: &str) {
    assert_eq!(
        Format::new(text).err(),
        Some(InvalidFormatError::Unsupported {
            directive: directive.to_owned()
        }),
    );
}

/// Checks the offsets `%z` reads at its edges: `Z` but not `z`, the colons
/// in one place and not the other, and an offset either side of a day.
#[test_case("Z", Some((0, "+0000")); "a capital Z")]
#[test_case("z", None; "a small z")]
#[test_case("-000001", Some((-1_000_000, "-000001")); "a second west")]
#[test_case("+05:3015", None; "a colon before the minutes alone")]
#[test_case("+0530:15", None; "a colon before the seconds alone")]
#[test_case("-23:59:59.999999", Some((-86_399_999_999, "-235959.999999")); "the last microsecond before a day west")]
#[test_case("+235959.9", Some((86_399_900_000, "+235959.900000")); "a tenth of a second short of a day east")]
#[test_case("+2400", None; "a day")]
fn an_offset_reads_as_python_reads_it(text: &str, expected: Option<(i64, &str)>) -> TestResult {
    let format = Format::new("%z")?;
    let Ok(moment) = DateTime::strptime(text, &format) else {
        assert_eq!(expected, None, "{text:?} should read");
        return Ok(());
    };
    let offset = moment.offset().map(|offset| offset.microseconds());
    let written = moment.strftime(&format)?;
    assert_eq!(
        Some((offset, written.as_str())),
        expected.map(|(microseconds, written)| (Some(microseconds), written))
    );
    Ok(())
}

/// Checks how a zone file no IANA key names is read, as `zoneinfo`'s C
/// module reads it: at the first and the last instant Python's `datetime`
/// holds, east and west of UTC; data of version 1; the last type of a zone
/// with no transition and no rule, where RFC 8536 takes the first; a rule
/// with no transition; the first type before the first transition where
/// every type is daylight time; and an offset of a day, which `%z` does not
/// write.
#[test_case(&[], &[(20_700, false)], None, FIRST_INSTANT, STAMP, Some("0001-01-01T05:45:00+0545"); "east at the first instant")]
#[test_case(&[], &[(20_700, false)], None, LAST_INSTANT, STAMP, None; "east at the last instant")]
#[test_case(&[], &[(-3_600, false)], None, FIRST_INSTANT, STAMP, None; "west at the first instant")]
#[test_case(&[], &[(-3_600, false)], None, LAST_INSTANT, STAMP, Some("9999-12-31T22:59:59-0100"); "west at the last instant")]
#[test_case(&[], &[(3_600, false), (7_200, false)], Some(""), 0, STAMP, Some("1970-01-01T02:00:00+0200"); "the last type with no transition")]
#[test_case(&[], &[(3_600, true), (7_200, true)], None, 0, STAMP, Some("1970-01-01T02:00:00+0200"); "the last type of version 1 data")]
#[test_case(&[], &[(3_600, true), (0, false)], Some("ABC-2"), 0, STAMP, Some("1970-01-01T02:00:00+0200"); "a rule with no transition")]
#[test_case(&[(TRANSITION, 1)], &[(3_600, true), (7_200, true)], Some(""), TRANSITION - 1, STAMP, Some("2001-09-09T02:46:39+0100"); "daylight time before the first transition")]
#[test_case(&[(TRANSITION, 1)], &[(3_600, true), (7_200, true)], Some(""), TRANSITION, STAMP, Some("2001-09-09T03:46:40+0200"); "daylight time at the first transition")]
#[test_case(&[], &[(86_400, false)], None, 0, "%Y-%m-%d %H", Some("1970-01-02 00"); "a day without the offset")]
#[test_case(&[], &[(86_400, false)], None, 0, STAMP, None; "a day with the offset")]
fn a_zone_file_reads_as_zoneinfo_reads_it(
    transitions: &[(i64, u8)],
    types: &[(i32, bool)],
    footer: Option<&str>,
    instant: i64,
    format: &str,
    expected: Option<&str>,
) -> TestResult {
    let folder = tempfile::tempdir()?;
    fs::write(folder.path().join("Zone"), tzif(transitions, types, footer))?;
    let tz = TzInfo::zoneinfo("Zone", &[folder.path().to_owned()])?;
    let format = Format::new(format)?;
    let stamp = DateTime::fromtimestamp(instant, &tz)
        .ok()
        .and_then(|moment| moment.strftime(&format).ok());
    assert_eq!(stamp.as_deref(), expected);
    Ok(())
}

/// Checks that a zone is refused where `zoneinfo` finds none and where it
/// reads the file otherwise than RFC 8536: a key it refuses, a key no
/// folder holds a file of, a file that does not read, and one whose first
/// type is daylight time before a type that is not, at another offset.
#[test]
fn a_zone_zoneinfo_finds_no_file_for_or_reads_otherwise_is_refused() -> TestResult {
    let folder = tempfile::tempdir()?;
    let tzpath = [folder.path().to_owned()];
    for key in ["/abs", "a//b", "a/./b", "../_/../x"] {
        let zone = TzInfo::zoneinfo(key, &tzpath);
        assert!(
            matches!(zone, Err(ZoneInfoError::InvalidKey { .. })),
            "{key:?}: {zone:?}"
        );
    }
    let zone = TzInfo::zoneinfo("../_/x", &tzpath);
    assert!(
        matches!(zone, Err(ZoneInfoError::NotFound { .. })),
        "{zone:?}"
    );
    let closed = folder.path().join("Closed");
    fs::write(&closed, tzif(&[], &[(0, false)], None))?;
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000))?;
    let zone = TzInfo::zoneinfo("Closed", &tzpath);
    assert!(
        matches!(zone, Err(ZoneInfoError::Unreadable { .. })),
        "{zone:?}"
    );
    fs::write(
        folder.path().join("Daylight"),
        tzif(&[(TRANSITION, 1)], &[(3_600, true), (0, false)], Some("")),
    )?;
    let zone = TzInfo::zoneinfo("Daylight", &tzpath);
    assert!(
        matches!(zone, Err(ZoneInfoError::Unsupported { .. })),
        "{zone:?}"
    );
    Ok(())
}

/// Checks both sides of the size limit of the regex gateway for the pattern
/// of a format, which Python's engine does not have: a format of 100,000
/// apostrophes reads a text of them, and one of 640,000 is refused with the
/// native engine's error, which names the limit, as the cause.
#[test]
fn the_size_limit_of_a_format_holds_on_both_sides() -> TestResult {
    let text = "'".repeat(100_000);
    DateTime::strptime(&text, &Format::new(&text)?)?;
    let text = "'".repeat(640_000);
    let read = DateTime::strptime(&text, &Format::new(&text)?);
    let Err(error @ StrptimeError::Uncompiled(_)) = read else {
        panic!("the pattern should be past the size limit: {read:?}");
    };
    let cause = error
        .source()
        .and_then(Error::source)
        .map(ToString::to_string);
    assert_eq!(
        cause.as_deref(),
        Some("Compiled regex exceeds size limit of 104857600 bytes.")
    );
    Ok(())
}

/// Checks that one format read from several threads at once compiles its
/// pattern once and reads the same datetime in each.
#[test]
fn a_format_is_shared_between_threads() -> TestResult {
    let format = Format::new("%Y-%m-%dT%H:%M:%S%z")?;
    let moments = thread::scope(|scope| {
        let readers: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| DateTime::strptime("2023-11-25T22:14:56+0530", &format)))
            .collect();
        readers
            .into_iter()
            .map(|reader| reader.join().expect("a reader should not panic"))
            .collect::<Vec<_>>()
    });
    for moment in moments {
        assert_eq!(moment?.strftime(&format)?, "2023-11-25T22:14:56+0530");
    }
    Ok(())
}

proptest! {
    /// Checks that no format and no text make `strptime` or `strftime`
    /// panic: a text reads or fails, and a datetime it reads writes in the
    /// format.
    #[test]
    fn any_stamp_reads_or_fails(
        format in prop::collection::vec(prop::sample::select(FORMAT_PARTS), 0..8),
        text in prop::collection::vec(prop::sample::select(TEXT_PARTS), 0..24),
    ) {
        let format = Format::new(&format.concat())
            .map_err(|error| TestCaseError::fail(error.to_string()))?;
        if let Ok(moment) = DateTime::strptime(&text.concat(), &format) {
            let _ = moment.strftime(&format);
        }
    }

    /// Checks that no instant makes `fromtimestamp` panic: an instant is a
    /// datetime of UTC or out of range.
    #[test]
    fn any_instant_is_a_datetime_or_out_of_range(timestamp: i64) {
        let _ = DateTime::fromtimestamp(timestamp, &TzInfo::UTC);
    }
}

/// Returns TZif data with the transitions `transitions`, each an instant
/// and the index of its type, and the local time types `types`, each an
/// offset in seconds and whether it is daylight time, every type named
/// `ABC`: of version 2 with the rule `footer`, or of version 1 where it is
/// `None`.
fn tzif(transitions: &[(i64, u8)], types: &[(i32, bool)], footer: Option<&str>) -> Vec<u8> {
    let header = |version: u8| {
        let mut header = b"TZif".to_vec();
        header.push(version);
        header.extend([0; 15]);
        for count in [0, 0, 0, transitions.len(), types.len(), 4] {
            header.extend(u32::try_from(count).expect("a count fits").to_be_bytes());
        }
        header
    };
    let block = |wide: bool| {
        let mut block = Vec::new();
        for (instant, _) in transitions {
            if wide {
                block.extend(instant.to_be_bytes());
            } else {
                block.extend(i32::try_from(*instant).expect("a time fits").to_be_bytes());
            }
        }
        block.extend(transitions.iter().map(|(_, index)| index));
        for (offset, daylight) in types {
            block.extend(offset.to_be_bytes());
            block.extend([u8::from(*daylight), 0]);
        }
        block.extend(b"ABC\0");
        block
    };
    let mut data = header(footer.map_or(0, |_| b'2'));
    data.extend(block(false));
    if let Some(footer) = footer {
        data.extend(header(b'2'));
        data.extend(block(true));
        data.extend(format!("\n{footer}\n").bytes());
    }
    data
}
