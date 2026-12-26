//! Unicode normalization of page names and links.

use test_case::test_case;
use wiki_pytext::unicode;

/// A name must use the same character repertoire during folding and normalization.
#[test]
fn case_mapping_and_normalization_share_a_unicode_version() {
    let (major, minor, patch) = unicode_normalization::UNICODE_VERSION;
    assert_eq!(unicode::VERSION, format!("{major}.{minor}.{patch}"));
}

/// Checks that canonical ordering works across character boundaries in both directions.
#[test_case("e\u{301}", "é", "e\u{301}"; "accented name")]
#[test_case("Å", "Å", "A\u{30a}"; "canonical equivalent")]
#[test_case("ﬃ", "ﬃ", "ﬃ"; "compatibility ligature is preserved")]
#[test_case("\u{344}", "\u{308}\u{301}", "\u{308}\u{301}"; "combining marks excluded from composition")]
#[test_case("a\u{315}\u{300}", "à\u{315}", "a\u{300}\u{315}"; "combining marks out of order")]
#[test_case("각", "각", "\u{1100}\u{1161}\u{11a8}"; "hangul syllable")]
fn normalization_reorders_and_combines(input: &str, composed: &str, decomposed: &str) {
    assert_eq!(unicode::nfc(input), composed);
    assert_eq!(unicode::nfd(input), decomposed);
}
