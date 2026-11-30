//! Tests for the readers of a block's fields: what the function differential
//! cannot show.
//!
//! The differential holds each reader to v1 on drawn blocks and on every
//! block of the corpora, through the composed block and through the line
//! grammar. This test pins that no block, key or line makes a reader panic,
//! including the lines v1 reads past the end of, but for the one input
//! `is_unset_field` states it panics on.

use proptest::prelude::*;
use wiki_format::Frontmatter;
use wiki_format::LineKey;

/// The keys every reader is asked for: those v1 reads, and others a drawn
/// block holds, one of them across two lines.
const KEYS: [&str; 8] = ["name", "title", "desc", "category", "tags", "k", "", "a\nk"];

/// Returns the pieces a drawn block is made of: fences, keys and their
/// colons, a key across two lines, quotes left open and closed with escapes
/// inside, the headers of block scalars, flow brackets, items, comments,
/// node properties, byte order marks, indentation, characters of every width
/// in UTF-8, and whatever else a text holds.
fn block() -> impl Strategy<Value = String> {
    let marks = vec![
        "---\n",
        "\n---",
        "...\n",
        "\n",
        "\n",
        "\n  ",
        "\n ",
        "name: ",
        "title:",
        "desc: ",
        "category: ",
        "tags:",
        "k:",
        "a\nk:",
        ": ",
        "- ",
        "# c",
        " # c",
        "\"",
        "'",
        "\\t",
        "\\x01",
        "\\",
        "|",
        ">-",
        "|2",
        "null",
        "!!str ",
        "&a ",
        "!t ",
        "[",
        "]",
        "{",
        "}",
        ",",
        "\u{feff}",
        "\r",
        "\0",
    ];
    let others = vec!["a", "\u{e9}", "\u{4e2d}", "\u{1f600}", "\t", "\u{3000}"];
    let piece = prop_oneof![
        5 => prop::sample::select(marks).prop_map(str::to_owned),
        2 => prop::sample::select(others).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..32).prop_map(|pieces| pieces.concat())
}

proptest! {
    /// Checks that every reader takes any block and key, that a search of a
    /// line takes any line and any key, and that the lines of the fields of
    /// a file are lines of the lines it is given, which may end above the
    /// end of its block.
    #[test]
    fn no_block_key_or_line_panics(text in block(), cut in 0..40_usize) {
        let block = Frontmatter::new(&text);
        let _ = (block.name(), block.title(), block.desc(), block.category());
        let _ = (block.comment_cuts_desc(), block.scalar_fields(), block.line_keys());
        for key in KEYS {
            let _ = (block.read_field(key), block.read_field_lines(key));
            let _ = (block.is_collection_field(key), block.quoted_controls(key));
            // A key with a line break is the input it states it panics on.
            if !key.contains('\n') {
                let _ = block.is_unset_field(key);
            }
        }
        let lines: Vec<&str> = text.split('\n').collect();
        for line in &lines {
            for key in [LineKey::Grammar, LineKey::Unkeyed, LineKey::Composed("name")] {
                let _ = wiki_format::field_value(line, key);
            }
            let _ = wiki_format::join_lines(line);
        }
        let given = &lines[..cut.min(lines.len())];
        let ranges = block.field_line_ranges(given, &KEYS);
        prop_assert!(
            ranges.iter().all(|&line| line >= 2 && line <= given.len()),
            "{ranges:?} of {} lines", given.len()
        );
    }
}
