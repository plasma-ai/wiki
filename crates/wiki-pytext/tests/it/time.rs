//! Reading and rendering the timestamps a wiki stores.

use std::thread;

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::InvalidFormatError;
use wiki_pytext::time::StrptimeError;
use wiki_pytext::time::TimeZone;

use crate::support::TestResult;

/// Checks that either offset directive accepts both compact and colon-separated offsets.
#[test_case("%z"; "compact directive")]
#[test_case("%:z"; "colon directive")]
fn offsets_locate_midnight_at_the_epoch(directive: &str) -> TestResult {
    let format = Format::new(&format!("%Y-%m-%dT%H:%M:%S{directive}"))?;
    let compact = Format::new("%z")?;
    let colon = Format::new("%:z")?;
    for (offset, micros, expected) in [
        ("Z", 0, "+00:00"),
        ("+0530", -19_800_000_000, "+05:30"),
        ("+05:30", -19_800_000_000, "+05:30"),
        ("-00:00:01", 1_000_000, "-00:00:01"),
        ("-010000.000005", 3_600_000_005, "-01:00:00.000005"),
        ("+235959.9", -86_399_900_000, "+23:59:59.900000"),
        ("-23:59:59.999999", 86_399_999_999, "-23:59:59.999999"),
    ] {
        let stamp = format!("1970-01-01T00:00:00{offset}");
        let moment = DateTime::strptime(&stamp, &format)?.expect("a full timestamp");
        assert_eq!(moment.timestamp_micros(), Some(micros), "{stamp}");
        assert_eq!(moment.strftime(&colon), expected, "{stamp}");
        assert_eq!(
            moment.strftime(&compact),
            expected.replace(':', ""),
            "{stamp}"
        );
    }
    Ok(())
}

/// Checks that missing clock fields default to midnight but a missing year never dates a page.
#[test]
fn partial_stamps_only_yield_a_date_when_the_year_is_known() -> TestResult {
    let date = DateTime::strptime("２０２４\t[2.29] %", &Format::new("%Y [%m.%d] %%")?)?
        .expect("a calendar date");
    assert_eq!(date.timestamp_micros(), None);
    assert_eq!(
        date.strftime(&Format::new("%Y-%m-%dT%H:%M:%S%z")?),
        "2024-02-29T00:00:00"
    );
    for (format, stamp) in [
        ("It's (%H:%M)", "IT\u{2bc}S\u{3000}( 8:٥)"),
        ("%d %% %%", " 3 % %"),
    ] {
        assert!(DateTime::strptime(stamp, &Format::new(format)?)?.is_none());
    }
    Ok(())
}

/// Checks that the first unknown directive is reported, including a dangling percent.
#[test_case("%Y-%j-%q", "%j"; "first of two")]
#[test_case("%%%", "%"; "after a literal percent")]
#[test_case("%\n", "%\n"; "line break")]
#[test_case("%:x", "%:"; "unknown colon directive")]
#[test_case("%Y%:", "%:"; "terminal colon")]
fn unsupported_directives_are_named(text: &str, expected: &str) {
    assert!(
        matches!(Format::new(text), Err(InvalidFormatError::Unsupported { directive }) if directive == expected)
    );
}

/// Checks that an offset has consistent separators and is shorter than a day.
#[test]
fn offset_colons_and_ranges_are_checked() -> TestResult {
    let offset = Format::new("%z")?;
    let read = |text| DateTime::strptime(text, &offset);
    for text in ["+05:3015", "+0530:15"] {
        assert!(matches!(read(text), Err(StrptimeError::Colons)), "{text}");
    }
    for text in ["+2400", "-24:00"] {
        assert!(
            matches!(read(text), Err(StrptimeError::OffsetOutOfRange)),
            "{text}"
        );
    }
    assert!(matches!(read("z"), Err(StrptimeError::Unmatched)));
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
#[test_case("%m-%d", "02-30"; "no year makes February this long")]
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
            before
                .join()
                .expect("reader panicked")?
                .expect("a full timestamp")
                .timestamp_micros(),
            Some(-1_000_000)
        );
        assert_eq!(
            after
                .join()
                .expect("reader panicked")?
                .expect("a full timestamp")
                .timestamp_micros(),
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
        let text = DateTime::from_unix_seconds(seconds, &TimeZone::UTC)?.strftime(&format);
        let read = DateTime::strptime(&text, &format)?.expect("a full timestamp");
        prop_assert_eq!(read.timestamp_micros(), Some(seconds * 1_000_000));
    }
}
