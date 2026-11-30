//! Tests for timestamps: what the function differential cannot show.
//!
//! The differential holds `strftime`, `strptime` and the pattern `strptime`
//! reads by to Python on drawn cases, under the search path of the harness's
//! environment, so these tests pin the rest: how the search path is read
//! from its variable, which directive a format that v1 does not take names,
//! that no format and no text panics, and what the Rust shape adds, a format
//! shared between threads.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::thread;

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::time;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::FormatError;
use wiki_pytext::time::TzInfo;

use crate::support::TestResult;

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
        Some(FormatError::Unsupported {
            directive: directive.to_owned()
        }),
    );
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
        assert_eq!(moment?.strftime(&format), "2023-11-25T22:14:56+0530");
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
