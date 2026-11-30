//! Tests for Python's `json`: what the function differential cannot show.
//!
//! The differential holds the strict reader, the plain reader with the
//! `repr` of what it reads, and the writer to Python's on drawn texts, so
//! these tests pin the rest: both sides of each limit of nesting, that a
//! value nested to the plain reader's limit is read, written and dropped on
//! a thread's stack, and that no text panics.

use std::thread;

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::LOADS_DEPTH_LIMIT;
use wiki_pytext::json::LoadError;
use wiki_pytext::json::NESTING_LIMIT;

use crate::support::TestResult;

/// The stack of a thread the engine starts, which is smaller than the main
/// thread's.
const THREAD_STACK: usize = 2 * 1024 * 1024;

/// The pieces a drawn JSON text is built from: every token, strings with
/// escapes and a lone surrogate, numbers past a double's range, the
/// constants, and characters out of place.
const PIECES: &[&str] = &[
    "[",
    "]",
    "{",
    "}",
    ",",
    ":",
    " ",
    "\n",
    "\"",
    "\\",
    "\"a\"",
    "\"\\u00e9\"",
    "\"\\ud800\"",
    "\"\\ud83d\\ude00\"",
    "\\u12",
    "0",
    "-",
    "1.5e3",
    "1e400",
    "-0",
    "NaN",
    "-Infinity",
    "null",
    "true",
    "fals",
    "\u{FEFF}",
    "\u{1}",
    "\u{E9}",
    "\u{1F600}",
];

/// Returns `levels` arrays and objects nested in turn, around a number.
fn nested(levels: usize) -> String {
    let opens: String = (0..levels)
        .map(|level| if level % 2 == 0 { "[" } else { "{\"a\": " })
        .collect();
    let closes: String = (0..levels)
        .rev()
        .map(|level| if level % 2 == 0 { "]" } else { "}" })
        .collect();
    format!("{opens}1{closes}")
}

/// Checks that the strict reader reads 127 levels of nesting and refuses
/// 128, counted on the text: no bracket inside a string counts, and a close
/// before its open counts below zero, as v1's count does, so the opens after
/// it reach the limit one later and the scanner's own error is given.
#[test_case(&nested(usize::from(NESTING_LIMIT) - 1), None; "the deepest it reads")]
#[test_case(
    &nested(usize::from(NESTING_LIMIT)),
    Some("nested more than 127 levels deep");
    "one level more"
)]
#[test_case(&format!("[\"{}\"]", "[".repeat(200)), None; "brackets in a string")]
#[test_case(
    &format!("[\"\\\"{}\"]", "[".repeat(200)),
    None;
    "brackets after an escaped quote"
)]
#[test_case(
    &format!("]{}", "[".repeat(usize::from(NESTING_LIMIT))),
    Some("Expecting value: line 1 column 1 (char 0)");
    "a close before its open counts below zero"
)]
#[test_case(
    &format!("]{}", "[".repeat(usize::from(NESTING_LIMIT) + 1)),
    Some("nested more than 127 levels deep");
    "the open past the room a close gives"
)]
fn the_strict_reader_counts_its_nesting_on_the_text(text: &str, error: Option<&str>) {
    let read = json::strict_loads(text);
    assert_eq!(
        read.map(|_| ()).map_err(|error| error.to_string()),
        error.map_or(Ok(()), |error| Err(error.to_owned()))
    );
}

/// Checks that an unterminated string's brackets open no nesting, so the
/// syntax error of the scanner is what the strict reader gives.
#[test]
fn an_unterminated_string_is_a_syntax_error_whatever_brackets_it_holds() {
    let text = format!("{{\"x\": \"{}", "[".repeat(200));
    let read = json::strict_loads(&text);
    assert!(
        matches!(&read, Err(LoadError::Syntax(error)) if error.to_string().starts_with("Unterminated string")),
        "{read:?}"
    );
}

/// Checks that the plain reader reads nesting to its limit and refuses one
/// level more, and that the deepest value it reads is written, its `repr`
/// written and dropped on a thread with the stack of one the engine starts.
#[test]
fn the_plain_reader_reads_to_its_limit_on_a_threads_stack() -> TestResult {
    let deepest = thread::Builder::new()
        .stack_size(THREAD_STACK)
        .spawn(|| {
            let text = nested(LOADS_DEPTH_LIMIT);
            let value = json::loads(&text)?;
            let written = json::dumps(&value, DumpOptions::default());
            let repr = value.py_repr();
            drop(value);
            let past = json::loads(&nested(LOADS_DEPTH_LIMIT + 1));
            Ok::<_, LoadError>((written.len(), repr.len(), past))
        })?
        .join()
        .map_err(|_panic| anyhow::anyhow!("the read panicked"))??;
    assert!(deepest.0 > 0 && deepest.1 > 0);
    assert_eq!(deepest.2, Err(LoadError::Depth));
    Ok(())
}

proptest! {
    /// Checks that no text panics either reader, and that a value the plain
    /// reader reads is written as a text it reads back to the same `repr`.
    #[test]
    fn no_text_panics_and_a_written_value_reads_back(
        pieces in prop::collection::vec(prop::sample::select(PIECES), 0..24),
        indent in prop::option::of(0..4_usize),
    ) {
        let text = pieces.concat();
        let _ = json::strict_loads(&text);
        if let Ok(value) = json::loads(&text) {
            let options = DumpOptions { indent, ..DumpOptions::default() };
            let read_back = json::loads(&json::dumps(&value, options));
            prop_assert_eq!(read_back.map(|value| value.py_repr()), Ok(value.py_repr()));
        }
    }
}
