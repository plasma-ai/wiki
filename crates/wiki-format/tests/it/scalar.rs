//! Tests for how a value is quoted and read: what the function differential
//! cannot show.
//!
//! The differential holds what `quote`, `unquote` and `is_plain_safe` return,
//! and the error they pass on, to the Python tool on drawn values. These
//! tests pin the two sides of the overflow the writers pass on, and that
//! `unquote` reads back every value `quote` writes.

use proptest::prelude::*;
use wiki_format::ConstructError;
use wiki_format::is_plain_safe;
use wiki_format::quote;
use wiki_format::unquote;

/// Checks both sides of the overflow of a sexagesimal float: 173 colons are
/// written plain, and 174 are an error of both writers.
#[test]
fn writers_pass_on_the_overflow_of_a_sexagesimal_float() {
    let below = format!("1{}.5", ":00".repeat(173));
    let past = format!("1{}.5", ":00".repeat(174));
    assert_eq!(is_plain_safe(&below), Ok(true));
    assert_eq!(quote(&below).as_deref(), Ok(below.as_str()));
    assert_eq!(is_plain_safe(&past), Err(ConstructError::FloatOverflow));
    assert_eq!(quote(&past), Err(ConstructError::FloatOverflow));
}

/// The pieces a drawn value is made of: the characters that make a value
/// quoted, escaped or read as structure, and any other.
fn value() -> impl Strategy<Value = String> {
    let marks = vec![
        "'",
        "\"",
        "''",
        "\\",
        "\\n",
        "\\x41",
        "\\u00e9",
        ":",
        ": ",
        " #",
        "-",
        "? ",
        "[",
        "&",
        "*",
        "!",
        "%",
        "@",
        "`",
        " ",
        "\t",
        "\n",
        "\r",
        "\u{0}",
        "\u{85}",
        "\u{2028}",
        "\u{fffe}",
        "yes",
        "1",
        "2001-02-30",
        "<<",
    ];
    let piece = prop_oneof![
        6 => prop::sample::select(marks).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..10).prop_map(|pieces| pieces.concat())
}

proptest! {
    /// Checks that `unquote` reads back every value `quote` writes.
    #[test]
    fn unquote_reads_back_what_quote_writes(value in value()) {
        if let Ok(quoted) = quote(&value) {
            prop_assert_eq!(unquote(&quoted), value.as_str());
        }
    }
}
