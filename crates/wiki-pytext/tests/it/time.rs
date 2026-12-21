//! Reading and rendering the timestamps a wiki stores.

use std::thread;

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Directive;
use wiki_pytext::time::Format;
use wiki_pytext::time::InvalidFormatError;
use wiki_pytext::time::StrptimeError;
use wiki_pytext::time::TzInfo;

use crate::support::TestResult;

/// Checks that either offset directive reads old and new stamps at the same instant.
#[test_case("Z", 0, "+0000", "+00:00"; "UTC")]
#[test_case("+0530", -19_800_000_000, "+0530", "+05:30"; "legacy")]
#[test_case("+05:30", -19_800_000_000, "+0530", "+05:30"; "colon")]
#[test_case("-00:00:01", 1_000_000, "-000001", "-00:00:01"; "west by one second")]
#[test_case("-010000.000005", 3_600_000_005, "-010000.000005", "-01:00:00.000005"; "fraction")]
#[test_case("+235959.9", -86_399_900_000, "+235959.900000", "+23:59:59.900000"; "short fraction")]
#[test_case("-23:59:59.999999", 86_399_999_999, "-235959.999999", "-23:59:59.999999"; "limit")]
fn offsets_locate_midnight_at_the_epoch(
    offset: &str,
    micros: i64,
    compact: &str,
    colon: &str,
) -> TestResult {
    let stamp = format!("1970-01-01T00:00:00{offset}");
    let output = Format::new("%z %:z")?;
    for directive in ["%z", "%:z"] {
        let format = Format::new(&format!("%Y-%m-%dT%H:%M:%S{directive}"))?;
        let moment = DateTime::strptime(&stamp, &format)?;
        assert_eq!(moment.timestamp_micros(), Some(micros), "{directive}");
        assert_eq!(moment.strftime(&output), format!("{compact} {colon}"));
    }
    Ok(())
}

/// Checks that literal punctuation, Unicode digits and omitted fields follow strptime.
#[test_case("%Y [%m.%d] %%", "２０２４\t[2.29] %", "2024-02-29T00:00:00"; "leap day")]
#[test_case("It's (%H:%M)", "IT\u{2bc}S\u{3000}( 8:٥)", "1900-01-01T08:05:00"; "clock alone")]
#[test_case("%d %% %%", " 3 % %", "1900-01-03T00:00:00"; "repeated literal percent")]
fn missing_fields_take_the_python_defaults(
    format: &str,
    stamp: &str,
    expected: &str,
) -> TestResult {
    let moment = DateTime::strptime(stamp, &Format::new(format)?)?;
    assert_eq!(moment.timestamp_micros(), None);
    assert_eq!(
        moment.strftime(&Format::new("%Y-%m-%dT%H:%M:%S%z")?),
        expected
    );
    Ok(())
}

/// Checks that the first unknown directive is reported, including a dangling percent.
#[test_case("%Y-%j-%q", "%j"; "first of two")]
#[test_case("%%%", "%"; "after a literal percent")]
#[test_case("%\n", "%\n"; "line break")]
#[test_case("%:x", "%:"; "unknown colon directive")]
#[test_case("%Y%:", "%:"; "terminal colon")]
fn unsupported_directives_are_named(text: &str, directive: &str) {
    assert_eq!(
        Format::new(text).err(),
        Some(InvalidFormatError::Unsupported {
            directive: directive.to_owned(),
        })
    );
}

/// Checks that a malformed offset or a repeated offset directive is diagnosed.
#[test]
fn offset_colons_and_ranges_are_checked() -> TestResult {
    let offset = Format::new("%z")?;
    for text in ["+05:3015", "+0530:15"] {
        let read = DateTime::strptime(text, &offset);
        assert!(
            matches!(read, Err(StrptimeError::Colons)),
            "{text}: {read:?}"
        );
    }
    for text in ["+2400", "-24:00"] {
        let read = DateTime::strptime(text, &offset);
        assert!(
            matches!(read, Err(StrptimeError::OffsetOutOfRange)),
            "{text}: {read:?}"
        );
    }
    assert!(matches!(
        DateTime::strptime("z", &offset),
        Err(StrptimeError::Unmatched)
    ));
    assert!(matches!(
        DateTime::strptime("+0530 +05:30", &Format::new("%z %:z")?),
        Err(StrptimeError::Repeated(Directive::ColonOffset))
    ));
    Ok(())
}

/// Checks that the whole text and every literal in the format must match.
#[test]
fn a_period_is_literal_and_a_final_newline_is_extra_text() -> TestResult {
    let date = Format::new("%Y.%m.%d")?;
    assert!(matches!(
        DateTime::strptime("2024-02-29", &date),
        Err(StrptimeError::Unmatched)
    ));
    assert!(matches!(
        DateTime::strptime("2024.02.29\n", &date),
        Err(StrptimeError::Unconverted)
    ));
    Ok(())
}

/// Checks that a syntactically valid date or time may still be outside the calendar.
#[test_case("%Y", "0000"; "year zero")]
#[test_case("%m-%d", "02-29"; "default year 1900")]
#[test_case("%Y-%m-%d", "2023-02-29"; "not a leap year")]
#[test_case("%S", "60"; "leap second")]
fn impossible_dates_are_refused(format: &str, stamp: &str) -> TestResult {
    let read = DateTime::strptime(stamp, &Format::new(format)?);
    assert!(matches!(read, Err(StrptimeError::OutOfRange)), "{read:?}");
    Ok(())
}

/// Checks that a format too large for the regex engine fails distinctly from bad input.
#[test]
fn oversized_formats_report_a_compilation_failure() -> TestResult {
    let text = "'".repeat(640_000);
    assert!(matches!(
        DateTime::strptime(&text, &Format::new(&text)?),
        Err(StrptimeError::Uncompiled(_))
    ));
    Ok(())
}

/// Checks that readers sharing one format can parse different stamps concurrently.
#[test]
fn a_shared_format_keeps_each_readers_instant() -> TestResult {
    let format = Format::new("%Y-%m-%dT%H:%M:%S%z")?;
    thread::scope(|scope| {
        let read = |text| DateTime::strptime(text, &format);
        let before = scope.spawn(move || read("1969-12-31T23:59:59Z"));
        let after = scope.spawn(move || read("1970-01-01T05:30:01+05:30"));
        assert_eq!(
            before.join().expect("reader panicked")?.timestamp_micros(),
            Some(-1_000_000)
        );
        assert_eq!(
            after.join().expect("reader panicked")?.timestamp_micros(),
            Some(1_000_000)
        );
        Ok(())
    })
}

proptest! {
    // Each drawn format compiles a fresh pattern.
    #![proptest_config(ProptestConfig::with_cases(32))]

    /// Checks that varying literal separators preserve a full stamp's instant.
    #[test]
    fn a_full_stamp_keeps_its_second(
        seconds in -62_135_596_800..=253_402_300_799_i64,
        parts in prop::collection::vec(
            prop::sample::select(vec![" ", "\u{3000}", "'", "\\", "(", "[", "%%", "*", "+", "."]),
            0..6,
        ),
    ) {
        let separator = parts.concat();
        let format = Format::new(&format!("%Y-%m-%d{separator}%H:%M:%S%:z"))?;
        let text = DateTime::fromtimestamp(seconds, &TzInfo::UTC)?.strftime(&format);
        let read = DateTime::strptime(&text, &format)?;
        prop_assert_eq!(read.timestamp_micros(), Some(seconds * 1_000_000));
    }
}

proptest! {
    /// Checks that every UTC instant inside Python's year range keeps its exact second.
    #[test]
    fn utc_preserves_every_representable_second(
        seconds in prop_oneof![any::<i64>(), -62_135_596_800..=253_402_300_799_i64],
    ) {
        let moment = DateTime::fromtimestamp(seconds, &TzInfo::UTC);
        if (-62_135_596_800..=253_402_300_799).contains(&seconds) {
            prop_assert_eq!(moment?.timestamp_micros(), Some(seconds * 1_000_000));
        } else {
            prop_assert!(moment.is_err());
        }
    }
}
