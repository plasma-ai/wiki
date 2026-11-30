//! Tests for the reading and writing of an index: what the function
//! differential cannot show.
//!
//! The differential holds each function to v1 on drawn indexes and on every
//! index of the corpora, so these tests pin the rest: that no text makes a
//! reader or a writer panic, and that the lines a reader hands back are the
//! ones it was given.

use proptest::prelude::*;
use wiki_format::Frontmatter;

/// Returns the pieces a drawn index is made of: the fences of a block, a
/// heading, the parts of a row, a formatter's escapes, the delimiter and
/// thematic breaks, blank lines, the white space Python strips and Rust does
/// not, characters of every width in UTF-8, and whatever else a text holds.
fn index() -> impl Strategy<Value = String> {
    let marks = vec![
        "---", "\u{feff}", "# ", "#", "[[", "]]", "|", ":", ": ", "\\[", "\\]", "\\_", "_", "***",
        "* * *", "___", "..", "[cat] ", "\n", "\n", "\n\n", " ", "\t", "\u{1f}", "\u{85}",
        "\u{3000}", "\r",
    ];
    let others = vec!["a", "b/", "\u{e9}", "\u{4e2d}", "\u{1f600}"];
    let piece = prop_oneof![
        6 => prop::sample::select(marks).prop_map(str::to_owned),
        2 => prop::sample::select(others).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..48).prop_map(|pieces| pieces.concat())
}

proptest! {
    /// Checks that an index reads and writes again with any delimiter, that
    /// every row and description of it reads and escapes, that the index
    /// escapes whole as a description whose later lines are rows, and that
    /// the run a reclaim takes leaves the end of the lines it was given.
    #[test]
    fn parse_then_render_never_panics(text in index(), delimiter in prop::sample::select(vec!["***", "---", ""])) {
        let read = wiki_format::parse_index(&text, delimiter);
        let frontmatter = read.frontmatter.unwrap_or_else(|| Frontmatter::new(""));
        let written = wiki_format::render_index("A", &frontmatter, &read.links, &read.user_content, delimiter);
        wiki_format::parse_index(&written, delimiter);
        for link in &read.links {
            wiki_format::escape_desc(&link.desc, delimiter);
        }
        wiki_format::escape_desc(&text, delimiter);
        let lines: Vec<&str> = text.split('\n').collect();
        for line in &lines {
            wiki_format::match_link_row(line);
        }
        let (_, remainder) = wiki_format::reclaim_link_run(&lines);
        prop_assert!(lines.ends_with(remainder));
    }
}
