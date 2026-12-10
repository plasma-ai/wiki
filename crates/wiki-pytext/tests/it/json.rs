//! Tests for Python's `json`: what the function differential cannot show.
//!
//! The differential holds the strict reader, the plain reader with the
//! `repr` of what it reads, and the writer to Python's on drawn texts, but
//! it takes any syntax error's text where Python raises one, so these tests
//! pin the rest: the text of each syntax error, both sides of each limit of
//! nesting, that a value nested to the plain reader's limit is read, written
//! and dropped on a thread's stack, and that no text panics.

use std::thread;

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Int;
use wiki_pytext::json::LOADS_DEPTH_LIMIT;
use wiki_pytext::json::LoadError;
use wiki_pytext::json::NESTING_LIMIT;
use wiki_pytext::json::StrictLoadError;

use crate::support;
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

/// A JSON text Python's scanner rejects, with the message CPython 3.14
/// gives: the problem, then the line, column and code point where it is.
struct Unparsed {
    text: &'static str,
    message: &'static str,
}

/// Texts Python's scanner rejects: one or more for each problem it names,
/// an exponent given back where no digit follows it, then places past a
/// character of two and of four bytes, on a later line and after a carriage
/// return.
const UNPARSED: &[Unparsed] = &[
    Unparsed {
        text: "",
        message: "Expecting value: line 1 column 1 (char 0)",
    },
    Unparsed {
        text: "[-]",
        message: "Expecting value: line 1 column 2 (char 1)",
    },
    Unparsed {
        text: "{1: 2}",
        message: "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)",
    },
    Unparsed {
        text: r#"{"a" 1}"#,
        message: "Expecting ':' delimiter: line 1 column 6 (char 5)",
    },
    Unparsed {
        text: "[1 2]",
        message: "Expecting ',' delimiter: line 1 column 4 (char 3)",
    },
    Unparsed {
        text: r#"{"a": 1 "b": 2}"#,
        message: "Expecting ',' delimiter: line 1 column 9 (char 8)",
    },
    Unparsed {
        text: r#"{"a": 1, }"#,
        message: "Illegal trailing comma before end of object: line 1 column 8 (char 7)",
    },
    Unparsed {
        text: "-",
        message: "Expecting value: line 1 column 1 (char 0)",
    },
    Unparsed {
        text: "[1e]",
        message: "Expecting ',' delimiter: line 1 column 3 (char 2)",
    },
    Unparsed {
        text: "[1.5E-]",
        message: "Expecting ',' delimiter: line 1 column 5 (char 4)",
    },
    Unparsed {
        text: "[1, ]",
        message: "Illegal trailing comma before end of array: line 1 column 3 (char 2)",
    },
    Unparsed {
        text: r#""abc"#,
        message: "Unterminated string starting at: line 1 column 1 (char 0)",
    },
    Unparsed {
        text: r#""abc\"#,
        message: "Unterminated string starting at: line 1 column 1 (char 0)",
    },
    Unparsed {
        text: "\"a\tb\"",
        message: "Invalid control character at: line 1 column 3 (char 2)",
    },
    Unparsed {
        text: r#""\x""#,
        message: r"Invalid \escape: line 1 column 2 (char 1)",
    },
    Unparsed {
        text: r#""\u12""#,
        message: r"Invalid \uXXXX escape: line 1 column 3 (char 2)",
    },
    Unparsed {
        text: r#""\u1234"#,
        message: r"Invalid \uXXXX escape: line 1 column 3 (char 2)",
    },
    Unparsed {
        text: r#""\u12g4""#,
        message: r"Invalid \uXXXX escape: line 1 column 3 (char 2)",
    },
    Unparsed {
        text: r#""\ud800\u12g4""#,
        message: r"Invalid \uXXXX escape: line 1 column 9 (char 8)",
    },
    Unparsed {
        text: "1 2",
        message: "Extra data: line 1 column 3 (char 2)",
    },
    Unparsed {
        text: "\u{FEFF}[]",
        message: "Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)",
    },
    Unparsed {
        text: r#""é" x"#,
        message: "Extra data: line 1 column 5 (char 4)",
    },
    Unparsed {
        text: r#"["😀" 1]"#,
        message: "Expecting ',' delimiter: line 1 column 6 (char 5)",
    },
    Unparsed {
        text: r#""é\q""#,
        message: r"Invalid \escape: line 1 column 3 (char 2)",
    },
    Unparsed {
        text: r#"["é", "😀\u00"]"#,
        message: r"Invalid \uXXXX escape: line 1 column 10 (char 9)",
    },
    Unparsed {
        text: "[\n1\n2]",
        message: "Expecting ',' delimiter: line 3 column 1 (char 4)",
    },
    Unparsed {
        text: "[1,\r\n x]",
        message: "Expecting value: line 2 column 2 (char 6)",
    },
    Unparsed {
        text: "{\"a\":\n  \"é\n\"}",
        message: "Invalid control character at: line 2 column 5 (char 10)",
    },
    Unparsed {
        text: "{\"a\": [1, 2,\n  ",
        message: "Expecting value: line 2 column 3 (char 15)",
    },
];

/// A JSON text Python reads, with the `repr` CPython 3.14 writes for the
/// value and the text `json.dumps` writes for it under its defaults.
struct Read {
    text: &'static str,
    repr: &'static str,
    dumped: &'static str,
}

/// Texts that hold every escape, constant and kind of value, and a key named
/// again, which no draw is sure to reach together.
const READ: &[Read] = &[
    Read {
        text: r#"[null, true, false, [], {}, "\"\\\/\b\f\n\r\t\u0001\u00e9"]"#,
        repr: r#"[None, True, False, [], {}, '"\\/\x08\x0c\n\r\t\x01é']"#,
        dumped: r#"[null, true, false, [], {}, "\"\\/\b\f\n\r\t\u0001\u00e9"]"#,
    },
    Read {
        text: "[NaN, Infinity, -Infinity, 1E+2, 1e-2, -0, 12]",
        repr: "[nan, inf, -inf, 100.0, 0.01, 0, 12]",
        dumped: "[NaN, Infinity, -Infinity, 100.0, 0.01, 0, 12]",
    },
    Read {
        text: r#"{"b": 1, "a": [1, {"c": 2}], "b": [2]}"#,
        repr: "{'b': [2], 'a': [1, {'c': 2}]}",
        dumped: r#"{"b": [2], "a": [1, {"c": 2}]}"#,
    },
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

/// Checks that both readers reject each text with Python's message, which
/// the differential does not compare.
#[test]
fn a_text_python_rejects_is_a_syntax_error_where_python_says() {
    let wrong: Vec<String> = UNPARSED
        .iter()
        .filter_map(|unparsed| {
            let strict = json::strict_loads(unparsed.text);
            let plain = json::loads(unparsed.text);
            let said = matches!(&strict, Err(StrictLoadError::Syntax(error)) if error.to_string() == unparsed.message)
                && matches!(&plain, Err(LoadError::Syntax(error)) if error.to_string() == unparsed.message);
            (!said).then(|| format!("{:?}: {strict:?}, {plain:?}", unparsed.text))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Checks that the plain reader reads each text into the value Python reads,
/// by its `repr`, and that the writer writes it as `json.dumps` does.
#[test]
fn a_text_python_reads_is_read_and_written_as_python_does() {
    let wrong: Vec<String> = READ
        .iter()
        .filter_map(|read| {
            let value = json::loads(read.text);
            let said = value.as_ref().is_ok_and(|value| {
                value.py_repr() == read.repr
                    && json::dumps(value, DumpOptions::default()) == read.dumped
            });
            (!said).then(|| format!("{:?}: {value:?}", read.text))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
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
        matches!(&read, Err(StrictLoadError::Syntax(error)) if error.to_string().starts_with("Unterminated string")),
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
    assert_eq!(deepest.2, Err(LoadError::TooDeep));
    Ok(())
}

/// Checks that a text past a limit of the plain reader fails on the fault
/// v1's reader meets first: nesting past the limit at its bracket, in text
/// order with a syntax error or an integer of more digits than Python reads,
/// and a lone surrogate only once the whole text has been read. A caller
/// tells them apart, as the word counts' cache fails a run on the digits
/// alone.
#[test_case(&format!("{}{}", past_the_limit(), many_digits()), "nested more than 512"; "nesting before digits")]
#[test_case(&format!("[{}, {}", many_digits(), past_the_limit()), "Exceeds the limit"; "digits before nesting")]
#[test_case(&format!("[1 2, {}", past_the_limit()), "Expecting ','"; "syntax before nesting")]
#[test_case(
    &format!("{}\"\\ud800\"{}", past_the_limit(), "]".repeat(LOADS_DEPTH_LIMIT + 1)),
    "nested more than 512";
    "nesting before a surrogate"
)]
#[test_case(&format!("[\"\\ud800\", {}]", many_digits()), "Exceeds the limit"; "digits after a surrogate")]
fn the_plain_reader_fails_on_the_fault_it_meets_first(text: &str, error: &str) {
    let read = json::loads(text).map_err(|error| error.to_string());
    assert!(
        read.as_ref().is_err_and(|shown| shown.starts_with(error)),
        "{read:?}"
    );
}

/// Checks that the plain reader refuses a string for a surrogate escape that
/// no escape beside it pairs, and reads a pair in either case: a backslash
/// an escape holds opens no escape of its own, so the text after it pairs
/// nothing.
#[test_case(r#""\ud83d\ude00""#, true; "a pair")]
#[test_case(r#""\uD83D\uDE00""#, true; "a pair in capitals")]
#[test_case(r#""\ud800""#, false; "a high surrogate alone")]
#[test_case(r#""\udc00""#, false; "a low surrogate alone")]
#[test_case(r#""\ud800\ud800\udc00""#, false; "a high surrogate before a pair")]
#[test_case(r#""\\ud83d\ude00""#, false; "a low surrogate after an escaped backslash")]
fn the_plain_reader_refuses_a_surrogate_no_escape_pairs(string: &str, paired: bool) {
    let read = json::loads(&format!("{{\"x\": {string}}}"))
        .map(|value| value.py_repr())
        .map_err(|error| error.to_string());
    if paired {
        assert_eq!(read, Ok("{'x': '\u{1F600}'}".to_owned()));
    } else {
        assert!(
            read.as_ref()
                .is_err_and(|shown| shown.starts_with("lone surrogate")),
            "{read:?}"
        );
    }
}

/// Returns the opens of arrays nested one level past the plain reader's
/// limit.
fn past_the_limit() -> String {
    "[".repeat(LOADS_DEPTH_LIMIT + 1)
}

/// Returns an integer of one digit more than Python's `int` reads from a
/// text.
fn many_digits() -> String {
    "1".repeat(json::INT_MAX_STR_DIGITS + 1)
}

/// Checks that integers of any size compare by their values, as Python's do,
/// across signs and past 64 bits.
#[test]
fn integers_compare_by_their_values() -> TestResult {
    let read = |text: &str| -> TestResult<Int> {
        match json::loads(text)? {
            json::Value::Int(int) => Ok(int),
            other => Err(anyhow::anyhow!("{text} reads as {other:?}")),
        }
    };
    let ascending = [
        read(&format!("-1{}", "0".repeat(40)))?,
        read("-99")?,
        read("-10")?,
        Int::from(-1_i64),
        read("-0")?,
        Int::from(1_usize),
        read("9")?,
        read("10")?,
        read(&format!("1{}", "0".repeat(40)))?,
    ];
    for (place, int) in ascending.iter().enumerate() {
        for (other_place, other) in ascending.iter().enumerate() {
            assert_eq!(int.cmp(other), place.cmp(&other_place), "{int} and {other}");
        }
    }
    Ok(())
}

proptest! {
    /// Checks that integers of 64 bits compare as Rust compares them.
    #[test]
    fn integers_of_64_bits_compare_as_their_values(left: i64, right: i64) {
        prop_assert_eq!(Int::from(left).cmp(&Int::from(right)), left.cmp(&right));
    }

    /// Checks that no text panics either reader, and that a value the plain
    /// reader reads is written as a text it reads back to the same `repr`.
    #[test]
    fn no_text_panics_and_a_written_value_reads_back(
        pieces in prop::collection::vec(prop::sample::select(PIECES), 0..24),
        indent in prop::option::of(0..4_usize),
    ) {
        let text = pieces.concat();
        support::ran(json::strict_loads(&text));
        if let Ok(value) = json::loads(&text) {
            let options = DumpOptions { indent, ..DumpOptions::default() };
            let read_back = json::loads(&json::dumps(&value, options));
            prop_assert_eq!(read_back.map(|value| value.py_repr()), Ok(value.py_repr()));
        }
    }
}
