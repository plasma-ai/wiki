//! Tests for Python's `str`: what the differential cannot show, which is
//! the text no draw is sure to reach and the units of a position.

use proptest::prelude::*;
use wiki_pytext::text;

use crate::support;

/// Pieces of a text that the helpers read otherwise than one character:
/// white space, line ends, a tab, the sigma, letters whose case maps to more
/// than one, a margin, and characters of each width in UTF-8.
const PIECES: &[&str] = &[
    " ",
    "\t",
    "\n",
    "\r",
    "\r\n",
    "\x0b",
    "\u{85}",
    "\u{2028}",
    "\u{3000}",
    "  ",
    "\t ",
    "a",
    "B",
    "\u{3A3}",
    "\u{3C3}",
    "\u{301}",
    "'",
    "\"",
    "\\",
    "\u{DF}",
    "\u{130}",
    "\u{FB03}",
    "\u{E9}",
    "\u{4E2D}",
    "\u{1F600}",
    "\u{E0001}",
];

/// Checks that every helper answers Python's answer for the empty text.
#[test]
fn every_helper_answers_python_for_the_empty_text() {
    assert_eq!(text::strip(""), "");
    assert_eq!(text::lstrip_chars("", "a"), "");
    assert_eq!(text::rstrip_chars("", ""), "");
    assert_eq!(text::split("").count(), 0);
    assert_eq!(text::splitlines("").count(), 0);
    assert_eq!(text::split_lines("").count(), 0);
    assert_eq!(text::expandtabs("", 4), "");
    assert_eq!(text::lower(""), "");
    assert_eq!(text::casefold(""), "");
    assert!(!text::isalpha(""));
    assert!(!text::isalnum(""));
    assert!(!text::isidentifier(""));
    assert!(text::isprintable(""));
    assert_eq!(text::dedent(""), "");
    assert_eq!(text::universal_newlines(""), "");
    assert_eq!(text::len(""), 0);
    assert_eq!(text::offset("", 3), 0);
}

proptest! {
    /// Checks that a code-point index maps to a byte offset on a character
    /// boundary, that the offsets of consecutive indexes take each character
    /// in turn, and that an index past the end maps to the end.
    #[test]
    fn an_index_maps_to_the_boundary_before_its_character(
        pieces in prop::collection::vec(any::<char>(), 0..24),
        past in 0..4_usize,
    ) {
        let text: String = pieces.iter().collect();
        let length = text::len(&text);
        prop_assert_eq!(length, pieces.len());
        for (index, c) in pieces.iter().enumerate() {
            let at = text::offset(&text, index);
            prop_assert!(text.is_char_boundary(at));
            prop_assert_eq!(text[at..].chars().next(), Some(*c));
        }
        prop_assert_eq!(text::offset(&text, length + past), text.len());
    }

    /// Checks that no text makes a helper panic.
    #[test]
    fn no_text_makes_a_helper_panic(
        pieces in prop::collection::vec(
            prop_oneof![
                any::<char>().prop_map(String::from),
                prop::sample::select(PIECES).prop_map(String::from),
            ],
            0..24,
        ),
        chars in prop::collection::vec(prop::sample::select(PIECES), 0..3),
        tabsize in 0..9_usize,
        index in 0..32_usize,
    ) {
        let text = pieces.concat();
        let chars = chars.concat();
        support::ran(text::strip(&text));
        support::ran(text::lstrip(&text));
        support::ran(text::rstrip(&text));
        support::ran(text::strip_chars(&text, &chars));
        support::ran(text::lstrip_chars(&text, &chars));
        support::ran(text::rstrip_chars(&text, &chars));
        support::ran(text::split(&text).count());
        support::ran(text::splitlines(&text).count());
        support::ran(text::split_lines(&text).count());
        support::ran(text::expandtabs(&text, tabsize));
        support::ran(text::lower(&text));
        support::ran(text::casefold(&text));
        support::ran(text::isalpha(&text));
        support::ran(text::isalnum(&text));
        support::ran(text::isidentifier(&text));
        support::ran(text::isprintable(&text));
        support::ran(text::dedent(&text));
        support::ran(text::universal_newlines(&text));
        support::ran(&text[text::offset(&text, index)..]);
    }
}
