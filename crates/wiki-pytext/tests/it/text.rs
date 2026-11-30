//! Tests for Python's `str`, `repr` and codec: what the differential cannot
//! show, which is the text no draw is sure to reach and the units of a
//! position.

use proptest::prelude::*;
use wiki_pytext::codec;
use wiki_pytext::codec::DecodeReason;
use wiki_pytext::repr;
use wiki_pytext::text;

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
    assert_eq!(repr::py_repr(""), "''");
    assert_eq!(codec::decode_utf8(b""), Ok(""));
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
        let _ = text::strip(&text);
        let _ = text::lstrip(&text);
        let _ = text::rstrip(&text);
        let _ = text::strip_chars(&text, &chars);
        let _ = text::lstrip_chars(&text, &chars);
        let _ = text::rstrip_chars(&text, &chars);
        let _ = text::split(&text).count();
        let _ = text::splitlines(&text).count();
        let _ = text::split_lines(&text).count();
        let _ = text::expandtabs(&text, tabsize);
        let _ = text::lower(&text);
        let _ = text::casefold(&text);
        let _ = text::isalpha(&text);
        let _ = text::isalnum(&text);
        let _ = text::isidentifier(&text);
        let _ = text::isprintable(&text);
        let _ = text::dedent(&text);
        let _ = text::universal_newlines(&text);
        let _ = &text[text::offset(&text, index)..];
        let _ = repr::py_repr(&text);
    }

    /// Checks that no bytes make the decoder panic, and that its error
    /// places the bytes that do not decode inside the text, after the
    /// longest part that does, and through its end where the text ends
    /// inside a character.
    #[test]
    fn no_bytes_make_the_decoder_panic(
        bytes in prop::collection::vec(any::<u8>(), 0..32),
    ) {
        match codec::decode_utf8(&bytes) {
            Ok(decoded) => prop_assert_eq!(decoded.as_bytes(), bytes.as_slice()),
            Err(error) => {
                prop_assert!(error.start() < error.end() && error.end() <= bytes.len());
                prop_assert_eq!(error.byte(), bytes[error.start()]);
                prop_assert!(std::str::from_utf8(&bytes[..error.start()]).is_ok());
                if error.reason() == DecodeReason::UnexpectedEndOfData {
                    prop_assert_eq!(error.end(), bytes.len());
                }
                let _ = error.to_string();
            }
        }
    }
}
