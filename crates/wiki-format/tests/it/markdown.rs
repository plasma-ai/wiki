//! Tests for the masks and the first heading of a page: what the function
//! differential cannot show.
//!
//! The differential holds each function to v1 on drawn pages and on every
//! index of the corpora, so these tests pin the rest: that no text makes a
//! mask or the heading panic, and that a mask keeps the lines of its text,
//! which every scan of `lint` relies on to name a line of the page.

use proptest::prelude::*;

/// Returns the pieces a drawn page is made of: fences and the runs that
/// close them, code spans, comments, indentation and tabs, headings and list
/// markers, line breaks of every kind, characters of every width in UTF-8,
/// and whatever else a text holds.
fn page() -> impl Strategy<Value = String> {
    let marks = vec![
        "```", "~~~", "`", "``", "<!--", "-->", "    ", "\t", "\n", "\n", "\n", "# ", "- ", "1. ",
        " ", "\r",
    ];
    let others = vec![
        "a",
        "\u{e9}",
        "\u{4e2d}",
        "\u{1f600}",
        "\u{2028}",
        "\u{3000}",
    ];
    let piece = prop_oneof![
        6 => prop::sample::select(marks).prop_map(str::to_owned),
        2 => prop::sample::select(others).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..48).prop_map(|pieces| pieces.concat())
}

/// Returns how many lines `text` has, split at its line feeds.
fn lines(text: &str) -> usize {
    text.split('\n').count()
}

proptest! {
    /// Checks that each mask, and the three in the order `lint` runs them,
    /// gives a text of as many lines as the one it masks.
    #[test]
    fn a_mask_keeps_the_lines_of_its_text(text in page()) {
        let code = wiki_format::mask_code(&text);
        prop_assert_eq!(lines(&code), lines(&text));
        prop_assert_eq!(lines(&wiki_format::mask_comments(&text)), lines(&text));
        prop_assert_eq!(lines(&wiki_format::mask_indented_code(&text)), lines(&text));
        let comments = wiki_format::mask_comments(&code);
        prop_assert_eq!(lines(&wiki_format::mask_indented_code(&comments)), lines(&text));
    }

    /// Checks that the heading found is a line of the text that ends with its
    /// title, and that replacing it rewrites that line alone.
    #[test]
    fn a_heading_is_a_line_of_its_text(text in page()) {
        let replaced = wiki_format::replace_heading(&text, "Name");
        let Some(heading) = wiki_format::find_heading(&text) else {
            prop_assert_eq!(replaced.as_ref(), text.as_str());
            return Ok(());
        };
        let line = text.split('\n').nth(heading.line).unwrap_or_default();
        prop_assert!(line.ends_with(heading.title), "{line:?} {heading:?}");
        prop_assert_eq!(lines(&replaced), lines(&text));
        for (index, (old, new)) in text.split('\n').zip(replaced.split('\n')).enumerate() {
            let expected = if index == heading.line { "# Name" } else { old };
            prop_assert_eq!(new, expected);
        }
    }
}
