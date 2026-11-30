//! Tests for the hand scanners: what the function differential cannot show.
//!
//! The differential holds each scanner to Python's `re` on drawn texts, so
//! these tests pin the rest: that no text makes a scan panic, and that every
//! span a scan returns cuts the text at character boundaries.

use proptest::prelude::*;
use wiki_format::patterns::CODE_SPAN;
use wiki_format::patterns::ESCAPED_WIKILINK;
use wiki_format::patterns::FENCE_OPEN;

/// The pieces a drawn text is made of: the characters the three patterns
/// name, characters of every width in UTF-8, and whatever else a text holds.
fn text() -> impl Strategy<Value = String> {
    let marks = vec!["`", "``", "```", "~~~", "\\[", "[", "\\", "\n", " ", "\t"];
    let others = vec!["a", "\u{e9}", "\u{4e2d}", "\u{1f600}", "\r", "\u{2028}"];
    let piece = prop_oneof![
        4 => prop::sample::select(marks).prop_map(str::to_owned),
        2 => prop::sample::select(others).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..24).prop_map(|pieces| pieces.concat())
}

proptest! {
    /// Checks that a scan of any text returns spans that cut it at character
    /// boundaries, each around what its pattern takes.
    #[test]
    fn scanners_return_spans_of_the_text(text in text()) {
        if let Some(span) = ESCAPED_WIKILINK.search(&text) {
            let found = text.get(span);
            prop_assert!(matches!(found, Some(r"\[[" | r"\[\[")), "{found:?}");
        }
        if let Some(span) = FENCE_OPEN.match_start(&text) {
            let fence = text.get(span).unwrap_or_default();
            prop_assert!(fence.len() >= 3, "{fence:?}");
            let marks = |mark| fence.bytes().all(|byte| byte == mark);
            prop_assert!(marks(b'`') || marks(b'~'), "{fence:?}");
        }
        let mut end = 0;
        for span in CODE_SPAN.finditer(&text) {
            prop_assert!(end <= span.start, "{span:?} after {end}");
            end = span.end;
            let found = text.get(span).unwrap_or_default();
            prop_assert!(found.len() >= 3, "{found:?}");
            prop_assert!(found.starts_with('`') && found.ends_with('`'), "{found:?}");
        }
    }
}
