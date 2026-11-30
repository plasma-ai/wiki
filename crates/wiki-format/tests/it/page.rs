//! Tests for the split of a page into its block and its content: what the
//! function differential cannot show.
//!
//! The differential holds each function to v1 on drawn pages and on every
//! index of the corpora, so these tests pin the rest: that no text makes the
//! split panic, and that the block and the content it gives are the text it
//! was given.

use proptest::prelude::*;

/// Returns the pieces a drawn page is made of: fences, indented and with
/// white space after them, byte order marks, line breaks of every kind,
/// characters of every width in UTF-8, and whatever else a text holds.
fn page() -> impl Strategy<Value = String> {
    let marks = vec![
        "---", "---", " ", "\t", "\u{feff}", "\u{1f}", "\u{3000}", "\n", "\n", "\n", "\r",
        "\u{85}", "a: b", "#",
    ];
    let others = vec!["a", "\u{e9}", "\u{4e2d}", "\u{1f600}"];
    let piece = prop_oneof![
        6 => prop::sample::select(marks).prop_map(str::to_owned),
        2 => prop::sample::select(others).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..32).prop_map(|pieces| pieces.concat())
}

proptest! {
    /// Checks that a page splits into a block its text opens with and
    /// content its text ends with, that a block and a line break before its
    /// content write the page again, that a page with no block is all
    /// content, and that the block of the lines of a file is its first lines.
    #[test]
    fn a_page_splits_into_its_own_text(text in page()) {
        let (frontmatter, content) = wiki_format::parse_page(&text);
        prop_assert!(text.ends_with(content));
        match frontmatter {
            None => prop_assert_eq!(content, text.as_str()),
            Some(frontmatter) => {
                prop_assert!(text.starts_with(frontmatter.as_str()));
                if frontmatter.as_str().len() < text.len() {
                    prop_assert_eq!(wiki_format::render_page(&frontmatter, content), text.as_str());
                } else {
                    prop_assert_eq!(content, "");
                }
            }
        }
        wiki_format::body_words(&text);
        let lines: Vec<&str> = text.split('\n').collect();
        if let Some((block, line_number)) = wiki_format::extract_frontmatter(&lines) {
            prop_assert!(line_number <= lines.len());
            prop_assert_eq!(block.as_str(), lines[..line_number].join("\n"));
        }
    }
}
