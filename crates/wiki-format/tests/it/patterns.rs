//! Tests for the patterns: what the function differential cannot show.
//!
//! The differential holds each pattern to Python's `re` on drawn texts, so
//! these tests pin the rest: that no text makes a scan panic, that every
//! span a scan returns cuts the text at character boundaries, and that a
//! pattern built for a key is built once for every thread, up to the bound
//! of its store.

use std::sync::Arc;
use std::thread;

use proptest::prelude::*;
use wiki_format::patterns;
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

/// Checks that a pattern built for a key is kept: every thread that asks for
/// the key again is given the one pattern, and another key another one.
#[test]
fn a_pattern_built_for_a_key_is_kept_for_every_thread() {
    let kept = patterns::field_extent("name");
    let asked: Vec<_> = thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| patterns::field_extent("name")))
            .collect();
        threads.into_iter().map(|thread| thread.join()).collect()
    });
    for pattern in asked {
        let pattern = pattern.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        assert!(Arc::ptr_eq(&kept, &pattern));
    }
    assert!(!Arc::ptr_eq(&kept, &patterns::field_extent("title")));
    assert!(!Arc::ptr_eq(&kept, &patterns::valued_extent("name")));
}

/// Checks both sides of the bound of a store: it keeps the patterns of 64
/// keys, and the pattern of one more key empties it, so the first key's is
/// built again.
#[test]
fn a_store_keeps_64_patterns_and_is_emptied_by_one_more() {
    let first = patterns::key_value("k0");
    for number in 1..64 {
        patterns::key_value(&format!("k{number}"));
    }
    assert!(Arc::ptr_eq(&first, &patterns::key_value("k0")));
    patterns::key_value("k64");
    assert!(!Arc::ptr_eq(&first, &patterns::key_value("k0")));
}
