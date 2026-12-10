//! Tests for timestamps: what the function differential cannot show.
//!
//! The differential holds `strftime`, `strptime` and the pattern `strptime`
//! reads by to Python on drawn cases, under the search path of the comparison's
//! environment, so these tests pin the rest: how the search path is read from
//! its variable, which directive a format that v1 does not take names, the
//! offsets and the keys at their edges, the first and the last instant Python
//! holds, how `zoneinfo` reads a zone file no IANA key names and which of v1's
//! reasons refuses one, both sides of the size limit of a format's pattern,
//! that no format and no text panics, and what the Rust shape adds, a format
//! shared between threads. Each answer of Python's is CPython 3.14.6's.

use std::error::Error;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::thread;

use anyhow::Context as _;
use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::time;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::InvalidFormatError;
use wiki_pytext::time::StrptimeError;
use wiki_pytext::time::TzInfo;
use wiki_pytext::time::ZoneInfoError;
use wiki_pytext::time::tzif::UnusableError;

use crate::support;
use crate::support::TestResult;

/// The format a zone's stamps are written in, v1's default.
const STAMP: &str = "%Y-%m-%dT%H:%M:%S%z";

/// The first instant Python's `datetime` holds, 0001-01-01 at midnight UTC.
const FIRST_INSTANT: i64 = -62_135_596_800;

/// The last instant Python's `datetime` holds, the last second of 9999 UTC.
const LAST_INSTANT: i64 = 253_402_300_799;

/// The last instant a transition of a zone file the engine reads may come
/// at, 9599-12-30T22:00:00Z: 400 years before jiff's last instant.
const LAST_TRANSITION: i64 = 240_779_426_400;

/// The first transition of a zone file the engine reads, `i64::MAX` seconds
/// before the last instant Python's `datetime` holds.
const FIRST_TRANSITION: i64 = i64::MIN + LAST_INSTANT + 1;

/// The first instant of 2023, 2023-01-01T00:00:00Z.
const YEAR_2023: i64 = 1_672_531_200;

/// The instant of the one transition of a drawn zone file.
const TRANSITION: i64 = 1_000_000_000;

/// A rule of daylight time as the IANA database writes one: four hours west
/// of UTC from the second Sunday of March to the first Sunday of November,
/// and five hours west otherwise. Daylight time is named `ABC`, as every
/// type of [`tzif`]'s data is, so a transition to it may come last.
const USUAL_RULE: &str = "XYZ5ABC,M3.2.0,M11.1.0";

/// A rule of daylight time an hour east of UTC from the 100th to the 200th
/// day of the year, and at UTC otherwise. Daylight time is named `ABC`, as
/// every type of [`tzif`]'s data is, so a transition to it may come last.
const SUMMER_RULE: &str = "XYZ0ABC,J100/0,J200/0";

/// The instant [`SUMMER_RULE`] ends daylight time in 2001,
/// 2001-07-18T23:00:00Z.
const SUMMER_END: i64 = 995_497_200;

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

/// Checks that the search path is the one folder `TZDIR` names, relative or
/// not, and the interpreter's own path where the variable is not set or is
/// empty.
#[test_case(None, &["/usr/share/zoneinfo", "/usr/lib/zoneinfo", "/usr/share/lib/zoneinfo", "/etc/zoneinfo"]; "not set")]
#[test_case(Some(""), &["/usr/share/zoneinfo", "/usr/lib/zoneinfo", "/usr/share/lib/zoneinfo", "/etc/zoneinfo"]; "empty")]
#[test_case(Some("/a/b"), &["/a/b"]; "absolute")]
#[test_case(Some("zones"), &["zones"]; "relative")]
#[test_case(Some("/a:/b"), &["/a:/b"]; "with a colon")]
fn the_search_path_is_the_folder_tzdir_names(variable: Option<&str>, folders: &[&str]) {
    let expected: Vec<PathBuf> = folders.iter().map(PathBuf::from).collect();
    assert_eq!(time::tzpath(variable.map(OsStr::new)), expected);
}

/// Checks that a format wiki does not take names the first `%` that opens
/// no directive of the nine, with what follows it, as the check of the
/// settings names it.
#[test_case("%Y-%j-%q", "%j"; "another directive")]
#[test_case("%Y%", "%"; "a percent sign at the end")]
#[test_case("%%%", "%"; "a percent sign after a doubled one")]
#[test_case("%\n", "%\n"; "a line break")]
#[test_case("%:x", "%:"; "a colon before another letter")]
#[test_case("%Y%:", "%:"; "a colon at the end")]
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

/// Checks that `%:z` writes an offset as Python 3.12's `strftime` writes it,
/// with a colon between each pair of digits, and reads one as `%z` does,
/// with the colons or without, so a stamp `%z` wrote reads too; and that a
/// format may not hold both, whose groups share a name.
#[test_case("+05:30", "+0530", "+05:30"; "with colons")]
#[test_case("+0530", "+0530", "+05:30"; "without colons")]
#[test_case("-01:00:05", "-010005", "-01:00:05"; "with seconds")]
#[test_case("-010000.000005", "-010000.000005", "-01:00:00.000005"; "with microseconds")]
#[test_case("Z", "+0000", "+00:00"; "a capital Z")]
fn a_colon_offset_writes_colons_and_reads_either_form(
    text: &str,
    plain: &str,
    colon: &str,
) -> TestResult {
    let colon_format = Format::new("%:z")?;
    let moment = DateTime::strptime(text, &colon_format)?;
    assert_eq!(moment.strftime(&Format::new("%z")?)?, plain);
    assert_eq!(moment.strftime(&colon_format)?, colon);
    assert!(matches!(
        DateTime::strptime("+0530 +05:30", &Format::new("%z %:z")?),
        Err(StrptimeError::Repeated(_))
    ));
    Ok(())
}

/// Checks how a zone file no IANA key names is read, as `zoneinfo`'s C
/// module reads it: at the first and the last instant Python's `datetime`
/// holds, east and west of UTC; data of version 1; the last type of a zone
/// with no transition and no rule, where RFC 8536 takes the first; a rule
/// with no transition; the first type before the first transition where
/// every type is daylight time; daylight time an hour from the standard
/// time next to it and a day from an earlier one, as a zone that crosses the
/// date line has; daylight time next to daylight time, whose offset from
/// standard time `zoneinfo` takes from the type after it, or from no type,
/// and daylight time at the offset of standard time; two clocks set back in
/// a row whose repeated hours do not overlap; two transitions at one
/// instant; a rule of daylight time as the IANA database writes one, with
/// no transition and after one; rules in the other forms of POSIX the IANA
/// database writes, with a quoted name, signed offsets and times, minutes
/// and seconds, and daylight time behind standard time; a rule whose first
/// change comes just over
/// four days after the last transition; a transition at the last instant
/// the engine reads one at, 400 years before jiff's last instant, with an
/// instant past jiff's last; and a first transition a second past where
/// `zoneinfo`'s sums in 64 bits wrap.
#[test_case(&[], &[(20_700, false)], None, FIRST_INSTANT, STAMP, Some("0001-01-01T05:45:00+0545"); "east at the first instant")]
#[test_case(&[], &[(20_700, false)], None, LAST_INSTANT, STAMP, None; "east at the last instant")]
#[test_case(&[], &[(-3_600, false)], None, FIRST_INSTANT, STAMP, None; "west at the first instant")]
#[test_case(&[], &[(-3_600, false)], None, LAST_INSTANT, STAMP, Some("9999-12-31T22:59:59-0100"); "west at the last instant")]
#[test_case(&[], &[(3_600, false), (7_200, false)], Some(""), 0, STAMP, Some("1970-01-01T02:00:00+0200"); "the last type with no transition")]
#[test_case(&[], &[(3_600, true), (7_200, true)], None, 0, STAMP, Some("1970-01-01T02:00:00+0200"); "the last type of version 1 data")]
#[test_case(&[], &[(3_600, true), (0, false)], Some("ABC-2"), 0, STAMP, Some("1970-01-01T02:00:00+0200"); "a rule with no transition")]
#[test_case(&[(TRANSITION, 1)], &[(3_600, true), (7_200, true)], Some(""), TRANSITION - 1, STAMP, Some("2001-09-09T02:46:39+0100"); "daylight time before the first transition")]
#[test_case(&[(TRANSITION, 1)], &[(3_600, true), (7_200, true)], Some(""), TRANSITION, STAMP, Some("2001-09-09T03:46:40+0200"); "daylight time at the first transition")]
#[test_case(&[(1_000_000_000, 1), (1_010_000_000, 0), (1_020_000_000, 1), (1_030_000_000, 2), (1_040_000_000, 3), (1_050_000_000, 2)], &[(-39_600, false), (-36_000, true), (46_800, false), (50_400, true)], Some(""), 1_045_000_000, STAMP, Some("2003-02-12T11:46:40+1400"); "daylight time a day from an earlier standard time")]
#[test_case(&[(TRANSITION, 2), (TRANSITION + 1_000_000, 1), (TRANSITION + 2_000_000, 0)], &[(3_600, false), (7_200, true), (10_800, true)], Some(""), TRANSITION + 1_500_000, STAMP, Some("2001-09-26T12:26:40+0200"); "daylight time after daylight time, before standard time")]
#[test_case(&[(TRANSITION, 2), (TRANSITION + 1_000_000, 1), (TRANSITION + 2_000_000, 2)], &[(3_600, false), (7_200, true), (10_800, true)], Some(""), TRANSITION + 1_500_000, STAMP, Some("2001-09-26T12:26:40+0200"); "daylight time between daylight times")]
#[test_case(&[(TRANSITION, 0), (TRANSITION + 1_000_000, 1)], &[(3_600, false), (3_600, true)], Some(""), TRANSITION + 1_500_000, STAMP, Some("2001-09-26T11:26:40+0100"); "daylight time at the offset of standard time")]
#[test_case(&[(TRANSITION, 1), (TRANSITION + 7_200, 2)], &[(7_200, false), (3_600, false), (0, false)], Some(""), TRANSITION + 1_800, STAMP, Some("2001-09-09T03:16:40+0100"); "two clocks set back whose repeated hours do not overlap")]
#[test_case(&[(TRANSITION, 1), (TRANSITION, 2)], &[(0, false), (3_600, false), (7_200, false)], Some(""), TRANSITION, STAMP, Some("2001-09-09T03:46:40+0200"); "two transitions at one instant")]
#[test_case(&[], &[(-18_000, false)], Some(USUAL_RULE), 1_688_169_600, STAMP, Some("2023-06-30T20:00:00-0400"); "a rule of daylight time with no transition")]
#[test_case(&[(TRANSITION, 1)], &[(-18_000, false), (-14_400, true)], Some(USUAL_RULE), 2 * TRANSITION, STAMP, Some("2033-05-17T23:33:20-0400"); "a rule of daylight time after a transition")]
#[test_case(&[], &[(0, false)], Some("<+0330>-3:30"), 1_688_169_600, STAMP, Some("2023-07-01T03:30:00+0330"); "a rule with a quoted name and minutes")]
#[test_case(&[], &[(0, false)], Some("<-03>+3<-02>,M3.5.0/-2,M10.5.0/-1"), 1_688_169_600, STAMP, Some("2023-06-30T22:00:00-0200"); "a rule with signed offsets and times")]
#[test_case(&[], &[(0, false)], Some("IST-1GMT0,M10.5.0,M3.5.0/1"), 1_688_169_600, STAMP, Some("2023-07-01T01:00:00+0100"); "a rule with daylight time behind standard time")]
#[test_case(&[], &[(0, false)], Some("XYZ5ABC4:30:15,J100/1:30:45,J200"), 1_688_169_600, STAMP, Some("2023-06-30T19:29:45-043015"); "a rule with seconds in an offset and a time")]
#[test_case(&[(SUMMER_END - 345_601, 1)], &[(7_200, false), (3_600, true)], Some(SUMMER_RULE), SUMMER_END + 1_800, STAMP, Some("2001-07-18T23:30:00+0000"); "a rule that changes the clock just over four days after the last transition")]
#[test_case(&[(LAST_TRANSITION, 1)], &[(0, false), (-3_600, false)], Some(""), LAST_INSTANT, STAMP, Some("9999-12-31T22:59:59-0100"); "a transition 400 years before jiff's last instant")]
#[test_case(&[(FIRST_TRANSITION, 1), (TRANSITION, 2)], &[(0, false), (7_200, false), (3_600, false)], Some(""), TRANSITION - 1_800, STAMP, Some("2001-09-09T03:16:40+0200"); "a first transition i64::MAX seconds before the last instant")]
fn a_zone_file_reads_as_zoneinfo_reads_it(
    transitions: &[(i64, u8)],
    types: &[(i32, bool)],
    footer: Option<&str>,
    instant: i64,
    format: &str,
    expected: Option<&str>,
) -> TestResult {
    let folder = tempfile::tempdir()?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fs::write(folder.path().join("Zone"), tzif(transitions, types, footer))?;
    let tz = TzInfo::zoneinfo("Zone", &[folder.path().to_owned()])?;
    let format = Format::new(format)?;
    let stamp = DateTime::fromtimestamp(instant, &tz)
        .ok()
        .and_then(|moment| moment.strftime(&format).ok());
    assert_eq!(stamp.as_deref(), expected);
    Ok(())
}

/// Checks that a local time takes the offset `zoneinfo` gives it with a
/// `fold` of 0: the offset before the change, at a time a clock set forward
/// skips or a clock set back repeats; and past the last transition, the
/// offset before the change at a time the zone's rule skips. A zone file in
/// which one local time is both skipped and repeated is refused
/// (`tzif::UnusableError::SkippedAndRepeated`).
#[test_case(&[(TRANSITION, 1)], &[(0, false), (3_600, false)], "", "2001-09-09T02:16:40", "+0000"; "a time a clock set forward skips")]
#[test_case(&[(TRANSITION, 1)], &[(3_600, false), (0, false)], "", "2001-09-09T02:16:40", "+0100"; "a time a clock set back repeats")]
#[test_case(&[(TRANSITION, 1)], &[(-18_000, false), (-14_400, true)], USUAL_RULE, "2033-03-13T02:30:00", "-0500"; "a time a rule skips after the last transition")]
fn a_local_time_takes_the_offset_zoneinfo_gives_it(
    transitions: &[(i64, u8)],
    types: &[(i32, bool)],
    footer: &str,
    local: &str,
    expected: &str,
) -> TestResult {
    let folder = tempfile::tempdir()?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fs::write(
        folder.path().join("Zone"),
        tzif(transitions, types, Some(footer)),
    )?;
    let tz = TzInfo::zoneinfo("Zone", &[folder.path().to_owned()])?;
    let naive = DateTime::strptime(local, &Format::new("%Y-%m-%dT%H:%M:%S")?)?;
    let offset = naive.replace_tzinfo(&tz).strftime(&Format::new("%z")?)?;
    assert_eq!(offset, expected);
    Ok(())
}

/// Checks that a zone is refused where `zoneinfo` finds no zone file: a key
/// it refuses, and a key no folder holds a file of, a folder or a name too
/// long for a file among them, each a zone v1 does not know and so with no
/// reason; and that a file that does not read is refused with v1's reason,
/// the platform's text for the error.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_zone_zoneinfo_finds_no_file_for_is_refused() -> TestResult {
    let folder = tempfile::tempdir()?;
    let tzpath = [folder.path().to_owned()];
    for key in ["/abs", "a//b", "a/./b", "../_/../x"] {
        let zone = TzInfo::zoneinfo(key, &tzpath);
        assert!(
            matches!(zone, Err(ZoneInfoError::InvalidKey { .. })),
            "{key:?}: {zone:?}"
        );
    }
    fs::create_dir(folder.path().join("Folder"))?;
    for key in ["../_/x", "Folder", &"A".repeat(300)] {
        let zone = TzInfo::zoneinfo(key, &tzpath);
        let Err(error @ ZoneInfoError::NotFound { .. }) = zone else {
            panic!("{key:?} should name no zone file: {zone:?}");
        };
        assert_eq!(error.reason(), None);
    }
    let closed = folder.path().join("Closed");
    fs::write(&closed, tzif(&[], &[(0, false)], None))?;
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000))?;
    // NOTE: Root reads a file of any mode, so the case holds for a plain
    // user alone.
    if fs::read(&closed).is_err() {
        let zone = TzInfo::zoneinfo("Closed", &tzpath);
        let Err(error @ ZoneInfoError::Unreadable { .. }) = zone else {
            panic!("a file of no permission should not read: {zone:?}");
        };
        assert_eq!(
            error.reason().as_deref(),
            Some("it cannot be read: Permission denied")
        );
    }
    Ok(())
}

/// Checks that a zone file `zoneinfo` reads otherwise than RFC 8536 is
/// refused for the reason v1 gives: one whose first type is daylight time
/// before a type that is not, at another offset; one that sets the clock
/// back by more than the time since the transition before; two that set it
/// back in a row, where the local times the first repeats reach or pass the
/// smaller wall-clock time of the second; one whose daylight type is a day
/// from the standard time before it; one whose transition is at an instant
/// below the one before it; and one whose rule of daylight time has a
/// zero-based day, which `zoneinfo` reads a day early, with no transition
/// and after one, or `J59`, which it reads as 29 February in a leap year, or
/// daylight time a day from standard time, or dates next to the end of a
/// year or that change order between years; one whose rule changes the
/// clock within four days of the last transition, where `zoneinfo` writes
/// some local times by its table of transitions; one with a transition in
/// the last 400 years jiff holds, where an instant past them is read 400
/// years before; and one with a transition more than `i64::MAX` seconds
/// before the last instant Python holds, where `zoneinfo` adds an offset to
/// it, or subtracts it from an instant, in 64 bits, which wrap.
#[test_case(&[(TRANSITION, 1)], &[(3_600, true), (0, false)], "", UnusableError::DaylightFirst; "daylight time before the first transition")]
#[test_case(&[(TRANSITION, 0), (TRANSITION + 600, 1)], &[(7_200, false), (-18_000, false)], "", UnusableError::SetBack; "a clock set back past the transition before")]
#[test_case(&[(TRANSITION, 1), (TRANSITION + 3_600, 2)], &[(7_200, false), (3_600, false), (0, false)], "", UnusableError::SetBacks; "two clocks set back whose repeated hours meet")]
#[test_case(&[(TRANSITION, 1), (TRANSITION + 5_400, 2)], &[(7_200, false), (3_600, false), (0, false)], "", UnusableError::SetBacks; "two clocks set back whose repeated hours overlap")]
#[test_case(&[(TRANSITION, 0), (TRANSITION + 1_000_000, 1), (TRANSITION + 2_000_000, 0)], &[(46_800, false), (-46_800, true)], "", UnusableError::DaylightDay; "daylight time a day from standard time")]
#[test_case(&[(TRANSITION, 1), (TRANSITION - 1_800, 2)], &[(0, false), (3_600, false), (7_200, false)], "", UnusableError::Descending; "a transition below the one before it")]
#[test_case(&[], &[(0, false)], "ABC0XYZ,100/0,200/0", UnusableError::RuleDay; "a zero-based day in the rule")]
#[test_case(&[(TRANSITION, 0)], &[(0, false), (3_600, true)], "ABC0XYZ,100/0,200/0", UnusableError::RuleDay; "a zero-based day in the rule after a transition")]
#[test_case(&[], &[(0, false)], "ABC0XYZ,J59/0,J300/0", UnusableError::RuleJ59; "the day J59 in the rule")]
#[test_case(&[], &[(0, false)], "ABC12XYZ-13,M3.2.0,M11.1.0", UnusableError::RuleApart; "daylight time a day from standard time in the rule")]
#[test_case(&[], &[(0, false)], "ABC0XYZ,M12.5.0/48,M12.2.0", UnusableError::RuleMargin; "dates of the rule next to the end of the year")]
#[test_case(&[], &[(0, false)], "ABC0XYZ,J56/-1,M2.5.3", UnusableError::RuleMargin; "dates of the rule that change order between years")]
#[test_case(&[(SUMMER_END - 1_800, 1)], &[(7_200, false), (3_600, true)], SUMMER_RULE, UnusableError::RuleNear; "a rule that changes the clock half an hour after the last transition")]
#[test_case(&[(SUMMER_END - 345_600, 1)], &[(7_200, false), (3_600, true)], SUMMER_RULE, UnusableError::RuleNear; "a rule that changes the clock four days after the last transition")]
#[test_case(&[(243_948_326_400, 1)], &[(0, false), (3_600, false)], "", UnusableError::Late; "a transition in 9700")]
#[test_case(&[(LAST_TRANSITION + 1, 1)], &[(0, false), (-3_600, false)], "", UnusableError::Late; "a transition a second past 400 years before jiff's last instant")]
#[test_case(&[(i64::MIN, 1)], &[(-18_000, false), (-14_400, false)], "", UnusableError::Early; "a transition at the first instant of 64 bits")]
#[test_case(&[(FIRST_TRANSITION - 1, 1), (TRANSITION, 2)], &[(0, false), (7_200, false), (3_600, false)], "", UnusableError::Early; "a first transition a second more than i64::MAX seconds before the last instant")]
fn a_zone_file_zoneinfo_reads_otherwise_is_refused(
    transitions: &[(i64, u8)],
    types: &[(i32, bool)],
    footer: &str,
    expected: UnusableError,
) -> TestResult {
    let folder = tempfile::tempdir()?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fs::write(
        folder.path().join("Zone"),
        tzif(transitions, types, Some(footer)),
    )?;
    let zone = TzInfo::zoneinfo("Zone", &[folder.path().to_owned()]);
    let Err(error @ ZoneInfoError::Unusable { .. }) = zone else {
        panic!("the zone file should not be one to use: {zone:?}");
    };
    assert_eq!(error.reason(), Some(expected.to_string()));
    Ok(())
}

/// A rule of daylight time from the 100th to the 200th day of the year,
/// five hours east of UTC otherwise, which `zoneinfo` reads only after a
/// second header of version 2 or later.
const RULE: &str = "ABC-5XYZ-6,J100,J200";

/// What `zoneinfo` makes of a zone file, as the engine answers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    /// A zone, which writes the instant of the test as the stamp.
    Stamp(&'static str),
    /// No zone the engine uses, for v1's reason.
    Refused(UnusableError),
}

/// Checks that a zone file is read by the versions of its headers as
/// `zoneinfo` reads them: a version byte that is no digit, in either header,
/// holds no TZif data; a first header of version 1 by its digit, where
/// `zoneinfo` reads the first block, and a second header of a version below
/// 2 over a rule, which `zoneinfo` does not read, are refused for v1's
/// reasons; and the other digits read as `zoneinfo` reads them.
#[test_case(b'A', b'2', "", Read::Refused(UnusableError::NoData); "a letter in the first header")]
#[test_case(b'2', b'A', "", Read::Refused(UnusableError::NoData); "a letter in the second header")]
#[test_case(b'1', b'2', RULE, Read::Refused(UnusableError::VersionOne); "the digit 1 in the first header")]
#[test_case(b'2', 0, RULE, Read::Refused(UnusableError::VersionBelow); "NUL in the second header over a rule")]
#[test_case(b'2', b'0', RULE, Read::Refused(UnusableError::VersionBelow); "the digit 0 in the second header over a rule")]
#[test_case(b'2', b'1', RULE, Read::Refused(UnusableError::VersionBelow); "the digit 1 in the second header over a rule")]
#[test_case(b'0', b'2', RULE, Read::Stamp("2033-05-18T09:33:20+0600"); "the digit 0 in the first header")]
#[test_case(b'9', b'1', "", Read::Stamp("2033-05-18T08:33:20+0500"); "the digit 1 in the second header over no rule")]
fn a_zone_file_is_read_by_the_versions_zoneinfo_reads(
    first: u8,
    second: u8,
    footer: &str,
    expected: Read,
) -> TestResult {
    let mut data = tzif(
        &[(TRANSITION, 1)],
        &[(3_600, false), (18_000, false)],
        Some(footer),
    );
    let later = data
        .windows(4)
        .rposition(|window| window == b"TZif")
        .context("the data should hold a second header")?;
    data[4] = first;
    data[later + 4] = second;
    let folder = tempfile::tempdir()?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fs::write(folder.path().join("Zone"), data)?;
    let read = match TzInfo::zoneinfo("Zone", &[folder.path().to_owned()]) {
        Ok(tz) => {
            let moment = DateTime::fromtimestamp(2 * TRANSITION, &tz)?;
            Read::Stamp(moment.strftime(&Format::new(STAMP)?)?.leak())
        }
        Err(ZoneInfoError::Unusable { reason, .. }) => Read::Refused(reason),
        Err(error) => return Err(error.into()),
    };
    assert_eq!(read, expected);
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
            support::ran(moment.strftime(&format));
        }
    }

    /// Checks that no instant makes `fromtimestamp` panic: an instant is a
    /// datetime of UTC or out of range.
    #[test]
    fn any_instant_is_a_datetime_or_out_of_range(timestamp: i64) {
        support::ran(DateTime::fromtimestamp(timestamp, &TzInfo::UTC));
    }
    /// Checks that no zone file makes `zoneinfo` panic, however it is cut
    /// or its bytes are changed: the counts of its first header, or any
    /// bytes, with a drawn rule in its footer or none. A file that reads
    /// gives each instant a datetime or none: at its transitions, across a
    /// year, and at the first and the last instant Python holds.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fn any_zone_file_reads_or_fails(
        transitions in prop::collection::vec((any::<i32>(), 0..4_u8), 0..4),
        types in prop::collection::vec((-90_000..90_000_i32, any::<bool>()), 1..4),
        footer in prop::option::weighted(0.8, prop::option::weighted(0.75, rule())),
        bare in prop::bool::weighted(0.75),
        count in prop::option::weighted(0.2, (0..6_usize, any::<u32>())),
        bytes in prop::option::weighted(
            0.4,
            prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..4),
        ),
        cut in prop::option::weighted(0.2, any::<prop::sample::Index>()),
    ) {
        let mut transitions: Vec<(i64, u8)> = transitions
            .into_iter()
            .map(|(instant, index)| (i64::from(instant), index))
            .collect();
        // NOTE: A rule that disagrees with the last transition is refused
        // before the checks of the rule itself, so a drawn rule reaches them
        // mostly on a file with no transition.
        if bare && matches!(footer, Some(Some(_))) {
            transitions.clear();
        }
        let footer = footer.map(Option::unwrap_or_default);
        let mut data = tzif(&transitions, &types, footer.as_deref());
        if let Some((index, value)) = count {
            data[20 + 4 * index..24 + 4 * index].copy_from_slice(&value.to_be_bytes());
        }
        for (at, value) in bytes.into_iter().flatten() {
            let at = at.index(data.len());
            data[at] = value;
        }
        if let Some(cut) = cut {
            data.truncate(cut.index(data.len()));
        }
        let folder = tempfile::tempdir().map_err(|error| TestCaseError::fail(error.to_string()))?;
        fs::write(folder.path().join("Zone"), &data)
            .map_err(|error| TestCaseError::fail(error.to_string()))?;
        if let Ok(tz) = TzInfo::zoneinfo("Zone", &[folder.path().to_owned()]) {
            let across = (0..12).map(|month| YEAR_2023 + month * 31 * 86_400);
            let instants = transitions
                .iter()
                .map(|(instant, _)| *instant)
                .chain(across)
                .chain([FIRST_INSTANT, LAST_INSTANT]);
            for instant in instants {
                support::ran(DateTime::fromtimestamp(instant, &tz));
            }
        }
    }
}

/// Returns a rule of a footer as POSIX writes the `TZ` variable, drawn from
/// the names, offsets, dates and times it takes and one of each it refuses:
/// of standard time alone, or with daylight time and the two dates it runs
/// between, each with the local time it changes the clock at or none.
fn rule() -> impl Strategy<Value = String> {
    let name = || prop::sample::select(vec!["ABC", "XYZ", "<+0330>", "<A-1>", "AB"]);
    let clock = || {
        prop::sample::select(vec![
            "0", "5", "-1", "+3:30", "4:30:15", "-12:00", "24:59:59", "167", "1:5",
        ])
    };
    let date = || {
        (
            prop::sample::select(vec![
                "M3.2.0", "M11.1.0", "M12.5.6", "M1.1.0", "M2.5.3", "J1", "J59", "J60", "J365",
                "0", "100", "365", "M13.1.0",
            ]),
            prop::option::of(clock()),
        )
            .prop_map(|(date, time)| time.map_or(date.to_owned(), |time| format!("{date}/{time}")))
    };
    let daylight =
        prop::option::weighted(0.75, (name(), prop::option::of(clock()), date(), date()));
    (name(), clock(), daylight).prop_map(|(name, offset, daylight)| match daylight {
        None => format!("{name}{offset}"),
        Some((other, shift, start, end)) => {
            let shift = shift.unwrap_or_default();
            format!("{name}{offset}{other}{shift},{start},{end}")
        }
    })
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
                // NOTE: A reader of data of version 2 skips the first block,
                // so a time past four bytes is cut to them there; in data of
                // version 1 it is the only block, and such a time fails.
                let narrow = if footer.is_some() {
                    (*instant).clamp(i32::MIN.into(), i32::MAX.into())
                } else {
                    *instant
                };
                block.extend(i32::try_from(narrow).expect("a time fits").to_be_bytes());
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
