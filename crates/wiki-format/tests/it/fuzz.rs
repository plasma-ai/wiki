//! Tests for the check the fuzz target runs: that no bytes make an entry
//! point of the crate panic, on the stable toolchain and with every change.
//!
//! The property test drives the check with drawn bytes, as the fuzz target
//! does with the fuzzer's.

use proptest::prelude::*;
use test_case::test_case;
use wiki_format::fuzz::LONGEST;

/// Returns the pieces a drawn text is made of: fences, keys of the schema,
/// quotes, flow brackets, indicators and node properties, index rows and the
/// delimiter, Markdown's fences, code spans, comments and headings, byte
/// order marks, line breaks of every kind, characters of every width in
/// UTF-8 and a combining mark beside them, and whatever else a text holds.
fn text() -> impl Strategy<Value = Vec<u8>> {
    let marks = vec![
        "---",
        "---",
        "\n",
        "\n",
        "\n",
        "\r\n",
        "\r",
        "\u{85}",
        "\u{2028}",
        "\u{feff}",
        " ",
        "\t",
        "name: ",
        "desc: ",
        "title: ",
        "created: ",
        "updated: ",
        "tags: ",
        "- ",
        "? ",
        ": ",
        "\"",
        "'",
        "[",
        "]",
        "{",
        "}",
        ", ",
        "#",
        " #",
        "&a ",
        "*a",
        "!t ",
        "|",
        ">",
        "|+",
        ">-2",
        "null",
        "...",
        "[[a|b]]: ",
        "\\[[",
        "***",
        "```",
        "~~~",
        "`",
        "    ",
        "<!--",
        "-->",
        "<!-- start: no-lint -->",
        "<!-- end: no-lint -->",
        "\"k\\nk\": ",
        "# ",
        "\u{1f}",
        "\u{1b}[31m",
        "12:30",
        "1e999",
        "0x1",
    ];
    let others = vec![
        "a",
        "\u{e9}",
        "\u{4e2d}",
        "\u{1f600}",
        "\u{3000}",
        "\u{fffd}",
        "\u{301}",
        "\u{2029}",
        "\u{b}",
        "\u{c}",
        "\u{1d}",
    ];
    let piece = prop_oneof![
        8 => prop::sample::select(marks).prop_map(str::to_owned),
        2 => prop::sample::select(others).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    let pieces =
        prop::collection::vec(piece, 0..64).prop_map(|pieces| pieces.concat().into_bytes());
    prop_oneof![
        4 => pieces,
        1 => prop::collection::vec(any::<u8>(), 0..256),
    ]
}

proptest! {
    /// Checks that no bytes make an entry point panic: the bytes of drawn
    /// texts and bytes that are no UTF-8.
    #[test]
    fn no_bytes_panic_an_entry_point(data in text()) {
        wiki_format::fuzz::check(&data);
    }
}

/// Checks that the check reads a text up to its bound, a block the line
/// grammar reads whose first key holds a line break among them, a block
/// whose repair leaves the stamp a line early, which the restamp after it
/// refuses as v1 raises, and neither a text past the bound nor bytes that
/// are no UTF-8.
#[test_case("a".repeat(LONGEST).as_bytes(), true; "a text of the bound")]
#[test_case(
    "---\n\"k\\nk\": v\n[a]: b\nc: \"\nk\nk: x\"\n---\n".as_bytes(),
    true;
    "a first key with a line break the line grammar reads"
)]
#[test_case(
    "---\n\u{feff}\u{feff}\u{feff}\nname: n\ndesc: d\ncreated: c\n  more\nupdated: u\ntitle: |0\n---\nn\n"
        .as_bytes(),
    true;
    "a repair the restamp after it refuses"
)]
#[test_case("a".repeat(LONGEST + 1).as_bytes(), false; "a text past the bound")]
#[test_case(&[b'-', 0xff, b'\n'], false; "bytes that are no UTF-8")]
fn the_check_reads_utf8_up_to_its_bound(data: &[u8], read: bool) {
    assert_eq!(wiki_format::fuzz::check(data), read);
}
