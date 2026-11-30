//! Tests for the writers of a block: what the function differential cannot
//! show.
//!
//! The differential holds each writer to v1 on drawn blocks and on every
//! block of the corpora. These tests pin the rest: that no block, key or
//! stamp panics a writer, that a writer of a stamp leaves every byte outside
//! the field it writes, which offsets in bytes on a character boundary keep,
//! that the strip of blank lines drops blank lines alone and the order of
//! fields moves whole lines, and what a writer does where v1 raises.

use proptest::prelude::*;
use wiki_format::ConstructError;
use wiki_format::Frontmatter;
use wiki_format::RepairError;
use wiki_format::RepairOptions;
use wiki_pytext::text;

use crate::support::TestResult;

/// Returns the pieces a drawn block is made of: fences, the keys of the
/// stamps and their colons, values a writer fills, keeps or replaces,
/// comments, node properties, quotes, carriage returns, and characters of
/// every width in UTF-8.
fn block() -> impl Strategy<Value = String> {
    let marks = vec![
        "---\n", "\n---", "...\n", "\n", "\n", "\r\n", "\n  ", "created:", "updated:", "name: ",
        ": ", " ", "''", "\"\"", "- ", "# c", " # c", "\"", "'", "&a ", "!t ", "|", "[", "{a: 1}",
    ];
    let others = vec![
        "2026",
        "a",
        "\u{e9}",
        "\u{4e2d}",
        "\u{1f600}",
        "\t",
        "\u{85}",
    ];
    let piece = prop_oneof![
        5 => prop::sample::select(marks).prop_map(str::to_owned),
        2 => prop::sample::select(others).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..24).prop_map(|pieces| pieces.concat())
}

/// Returns the pieces a drawn block a repair is given is made of: fences,
/// the keys a repair reads and their colons, values with none and the word
/// `null`, blank lines and lines of white space, byte order marks, the
/// headers of block scalars, quotes and brackets left open, anchors and
/// aliases, comments, carriage returns, and characters of every width in
/// UTF-8.
fn repaired_block() -> impl Strategy<Value = String> {
    let marks = vec![
        "---\n",
        "\n---",
        "...\n",
        "\n",
        "\n",
        "\n\n",
        "\n  \n",
        "\n \t",
        "\r\n",
        "\n  ",
        "\u{feff}",
        "name:",
        "desc:",
        "title:",
        "category:",
        "created:",
        "updated:",
        "tags:",
        "k:",
        "a b:",
        ": ",
        " ",
        "null",
        "''",
        "\"\"",
        "- ",
        "# c",
        " # c",
        "\"",
        "'",
        "&a ",
        "*a",
        "!t ",
        "|",
        "|+",
        ">-",
        "|2",
        "[",
        "{",
        "]",
        "}",
    ];
    let others = vec![
        "2026",
        "a",
        "\u{e9}",
        "\u{4e2d}",
        "\u{1f600}",
        "\t",
        "\u{85}",
    ];
    let piece = prop_oneof![
        5 => prop::sample::select(marks).prop_map(str::to_owned),
        2 => prop::sample::select(others).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..32).prop_map(|pieces| pieces.concat())
}

/// Returns a stamp: one of a clock, one with a backslash or a quote, one a
/// plain scalar would misread, or any text.
fn stamp() -> impl Strategy<Value = String> {
    let stamps = vec![
        "2026-01-02T03:04:05Z",
        "2026\\01\\02",
        "it's",
        "null",
        "# 1",
        "1:30",
        "\u{e9}t\u{e9} 2026",
    ];
    prop_oneof![
        3 => prop::sample::select(stamps).prop_map(str::to_owned),
        1 => any::<String>(),
    ]
}

/// Checks that `written` keeps the bytes of `text` before `start` and
/// from `end` on, as a writer that replaces that span alone writes it.
fn keeps_outside(written: &str, text: &str, start: usize, end: usize) -> Result<(), TestCaseError> {
    prop_assert!(
        written.starts_with(&text[..start]),
        "{written:?} of {text:?}"
    );
    prop_assert!(written.ends_with(&text[end..]), "{written:?} of {text:?}");
    Ok(())
}

proptest! {
    /// Checks that every writer takes any block, key and stamp, failing on
    /// none but a stamp a strict reader's constructor overflows on, and
    /// that a stamp written into a block leaves its bytes outside the field
    /// of the key, or outside the place a missing one is added.
    #[test]
    fn no_block_panics_a_writer_and_each_keeps_what_lies_outside_its_field(
        text in block(),
        now in stamp(),
        desc in any::<String>(),
    ) {
        let block = Frontmatter::new(&text);
        for (key, before) in [("created", Some("updated")), ("updated", None), ("name", Some("k"))] {
            let (restamped, filled) = match (block.restamp(key, &now), block.fill_stamp(key, &now, before)) {
                (Ok(restamped), Ok(filled)) => (restamped, filled),
                (restamped, filled) => {
                    prop_assert!(restamped.err().is_none_or(|error| error == ConstructError::FloatOverflow));
                    prop_assert!(filled.err().is_none_or(|error| error == ConstructError::FloatOverflow));
                    continue;
                }
            };
            if let Some(span) = block.field_span(key) {
                keeps_outside(restamped.as_str(), &text, span.start, span.end)?;
                keeps_outside(filled.as_str(), &text, span.start, span.end)?;
            } else {
                let at = before
                    .and_then(|before| block.field_span(before))
                    .map_or_else(|| block.block_end(), |span| span.start);
                keeps_outside(filled.as_str(), &text, at, at)?;
            }
        }
        let built = wiki_format::build_frontmatter(&now, &now, &now, &desc);
        prop_assert!(built.err().is_none_or(|error| error == ConstructError::FloatOverflow));
    }
}

proptest! {
    /// Checks that no block, name or stamp panics a writer of the repair, that
    /// the repair fails on none but a value a strict reader's constructor
    /// overflows on and a field that spans no line, that the strip of blank
    /// lines keeps every other line in its order, and that the order of the
    /// fields of a block of more than one line moves its lines and keeps
    /// every one of them.
    #[test]
    fn no_block_panics_a_repair_and_each_writer_keeps_its_lines(
        text in repaired_block(),
        name in stamp(),
        now in stamp(),
        title in proptest::option::of(stamp()),
        options in (any::<bool>(), any::<bool>(), any::<bool>()),
    ) {
        let block = Frontmatter::new(&text);
        let (title_unset, category, order) = options;
        let options = RepairOptions { title: title_unset, category, order };
        match block.repair(&name, &now, options) {
            Ok(_) | Err(RepairError::Construct(ConstructError::FloatOverflow) | RepairError::NoKeyLine(_)) => {}
            Err(error) => prop_assert!(false, "{error:?} of {text:?}"),
        }
        let stripped = block.strip_blank_lines();
        let mut kept = stripped.as_str().split('\n');
        for line in text.split('\n') {
            if !text::strip(line).is_empty() {
                prop_assert!(kept.any(|kept| kept == line), "{line:?} of {text:?}");
            }
        }
        let ordered = block.order();
        if text.contains('\n') {
            let mut lines: Vec<&str> = text.split('\n').collect();
            let mut moved: Vec<&str> = ordered.as_str().split('\n').collect();
            lines.sort_unstable();
            moved.sort_unstable();
            prop_assert_eq!(lines, moved);
        }
        let seeded = match &title {
            Some(title) => block.seed_title(title),
            None => Ok(block.seed_title_placeholder()),
        };
        prop_assert!(seeded.err().is_none_or(|error| error == ConstructError::FloatOverflow));
    }
}

/// Checks that a repair errs where v1 splits the key line of a field past
/// its end, a field whose key line is the last line of a block with no
/// closing fence, and repairs the same block once it closes.
#[test]
fn a_repair_of_a_field_on_the_last_line_of_an_open_block_errs() -> TestResult {
    let options = RepairOptions::default();
    for key in ["name", "desc", "created", "updated"] {
        let open = Frontmatter::new(&format!("---\nk: v\n{key}:"));
        let error = open.repair("n", "2026-01-02", options).err();
        assert_eq!(error, Some(RepairError::NoKeyLine(key.to_owned())), "{key}");
        let closed = Frontmatter::new(&format!("---\nk: v\n{key}:\n---"));
        assert!(closed.repair("n", "2026-01-02", options).is_ok(), "{key}");
    }
    let open = Frontmatter::new("---\nname: a\ntitle:");
    let unset = RepairOptions {
        title: true,
        ..RepairOptions::default()
    };
    assert!(open.repair("n", "2026-01-02", options).is_ok());
    assert_eq!(
        open.repair("n", "2026-01-02", unset).err(),
        Some(RepairError::NoKeyLine("title".to_owned()))
    );
    Ok(())
}

/// Checks that a field whose key line is the last line of a block with no
/// closing fence, which spans no line and which v1 splits past its end, is
/// left as it is by both writers of a stamp.
#[test]
fn a_field_on_the_last_line_of_an_open_block_is_left_as_it_is() -> TestResult {
    let block = Frontmatter::new("---\nname: a\nupdated:");
    assert_eq!(block.field_span("updated"), Some(12..12));
    assert_eq!(block.restamp_updated("2026-01-02")?, block);
    assert_eq!(block.fill_stamp("updated", "2026-01-02", None)?, block);
    Ok(())
}
