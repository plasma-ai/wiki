//! Tests for Python's `repr` of a str: what the differential cannot show,
//! which is that no text panics.

use proptest::prelude::*;
use wiki_pytext::repr;

use crate::support;

/// Pieces of a text that `repr` writes otherwise than itself: each quote, a
/// backslash, characters it escapes, and characters of each width in UTF-8.
const PIECES: &[&str] = &[
    "'",
    "\"",
    "\\",
    "\n",
    "\r",
    "\t",
    "\0",
    "\x7f",
    "\u{85}",
    "\u{A0}",
    "\u{AD}",
    "\u{2028}",
    "a",
    "\u{E9}",
    "\u{4E2D}",
    "\u{1F600}",
    "\u{E0001}",
];

/// Checks that the empty text is written as Python writes it.
#[test]
fn the_empty_text_is_written_as_python_writes_it() {
    assert_eq!(repr::py_repr(""), "''");
}

proptest! {
    /// Checks that no text makes `repr` panic.
    #[test]
    fn no_text_makes_repr_panic(
        pieces in prop::collection::vec(
            prop_oneof![
                any::<char>().prop_map(String::from),
                prop::sample::select(PIECES).prop_map(String::from),
            ],
            0..24,
        ),
    ) {
        support::ran(repr::py_repr(&pieces.concat()));
    }
}
