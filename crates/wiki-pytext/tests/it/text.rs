//! Tests for Python string operations on page text.

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::text;

/// Checks that wiki lines split only at LF while Python also recognizes Unicode breaks.
#[test_case("", &[], &[]; "empty input")]
#[test_case("\n\n", &["", ""], &["", ""]; "two empty lines")]
#[test_case("a\r\nb\rc\u{2028}d\n", &["a\r", "b\rc\u{2028}d"], &["a", "b", "c", "d"]; "mixed breaks and final newline")]
#[test_case("a\x0bb\u{85}c", &["a\x0bb\u{85}c"], &["a", "b", "c"]; "unterminated last line")]
fn line_boundaries_depend_on_the_reader(input: &str, wiki: &[&str], python: &[&str]) {
    assert_eq!(text::split_lines(input).collect::<Vec<_>>(), wiki);
    assert_eq!(text::splitlines(input).collect::<Vec<_>>(), python);
}

/// Checks that lowering uses the context of sigma while folding expands letters for comparison.
#[test_case("Σ ΟΣ ΟΣΑ", "σ ος οσα", "σ οσ οσα"; "isolated final and medial sigma")]
#[test_case("Α\u{301}Σ\u{301}", "α\u{301}ς\u{301}", "α\u{301}σ\u{301}"; "accents around final sigma")]
#[test_case("ΑΣ\u{301}Α", "ασ\u{301}α", "ασ\u{301}α"; "accent before another letter")]
#[test_case("Straße İ", "straße i\u{307}", "strasse i\u{307}"; "sharp s and dotted i")]
fn lowering_and_folding_preserve_context(input: &str, lower: &str, folded: &str) {
    assert_eq!(text::lower(input), lower);
    assert_eq!(text::casefold(input), folded);
}

/// Checks that words, identifiers and letters use distinct Unicode classes.
#[test_case("", false, false, false; "empty")]
#[test_case("Été", true, true, true; "accented letters")]
#[test_case("e\u{301}", false, false, true; "combining mark after a letter")]
#[test_case("²", false, true, false; "superscript")]
#[test_case("a٢", false, true, true; "decimal continuation")]
#[test_case("٢a", false, true, false; "decimal start")]
fn character_classes_distinguish_names(input: &str, alpha: bool, alnum: bool, identifier: bool) {
    assert_eq!(text::isalpha(input), alpha);
    assert_eq!(text::isalnum(input), alnum);
    assert_eq!(text::isidentifier(input), identifier);
}

/// Checks that Python whitespace separates words but only tabs and spaces form a margin.
#[test]
fn whitespace_and_indentation_have_different_rules() {
    let words = "\x1c\u{a0}one\u{3000} \ttwo\x1f";
    assert_eq!(text::strip(words), "one\u{3000} \ttwo");
    assert_eq!(text::split(words).collect::<Vec<_>>(), ["one", "two"]);
    assert_eq!(
        text::dedent("  \tfirst\n\u{a0}\n   next\n"),
        "\tfirst\n\n next\n"
    );
    assert_eq!(text::expandtabs("é\tX\r\tX\n\t", 4), "é   X\r    X\n    ");
    assert_eq!(text::expandtabs("a\tb", 0), "ab");
}

proptest! {
    /// Checks that slicing at a character offset keeps exactly the requested prefix.
    #[test]
    fn offsets_count_code_points_and_clamp_at_the_end(
        chars in prop::collection::vec(any::<char>(), 0..32),
        index in 0..40_usize,
    ) {
        let input: String = chars.iter().collect();
        let prefix: String = chars.iter().take(index).collect();
        prop_assert_eq!(text::len(&input), chars.len());
        prop_assert_eq!(&input[..text::offset(&input, index)], prefix);
    }
}
