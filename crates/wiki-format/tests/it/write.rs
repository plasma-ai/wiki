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
use test_case::test_case;
use wiki_format::Frontmatter;
use wiki_format::RepairError;
use wiki_format::RepairOptions;
use wiki_pytext::text;

use crate::support;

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
    /// Checks that every writer takes any block, key and stamp, and that a
    /// stamp written into a block leaves its bytes outside the field of the
    /// key, or outside the place a missing one is added.
    #[test]
    fn no_block_panics_a_writer_and_each_keeps_what_lies_outside_its_field(
        text in block(),
        now in stamp(),
        desc in any::<String>(),
    ) {
        let block = Frontmatter::new(text.as_str());
        for (key, before) in [("created", Some("updated")), ("updated", None), ("name", Some("k"))] {
            let (Ok(restamped), Ok(filled)) =
                (block.restamp(key, &now), block.fill_stamp(key, &now, before))
            else {
                continue;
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
        support::ran(wiki_format::build_frontmatter(&now, &now, &now, &desc));
    }
}

proptest! {
    /// Checks that no block, name or stamp panics a writer of the repair,
    /// that the strip of blank lines keeps every other line in its order, and
    /// that the order of the fields of a block of more than one line moves
    /// its lines and keeps every one of them.
    #[test]
    fn no_block_panics_a_repair_and_each_writer_keeps_its_lines(
        text in repaired_block(),
        name in stamp(),
        now in stamp(),
        title in proptest::option::of(stamp()),
        options in (any::<bool>(), any::<bool>(), any::<bool>()),
    ) {
        let block = Frontmatter::new(text.as_str());
        let (title_unset, category, order) = options;
        let options = RepairOptions { title: title_unset, category, order };
        support::ran(block.repair(&name, &now, options));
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
        support::ran(match &title {
            Some(title) => block.seed_title(title),
            None => block.seed_title_placeholder(),
        });
    }
}

/// Checks that a repair fails on the last line of an open block.
#[test_case("---\nk: v\nname:", false, "name"; "a name on the last line of an open block")]
#[test_case("---\nk: v\ndesc:", false, "desc"; "a desc on the last line of an open block")]
#[test_case("---\nk: v\ncreated:", false, "created"; "a created on the last line of an open block")]
#[test_case("---\nk: v\nupdated:", false, "updated"; "an updated on the last line of an open block")]
#[test_case("---\nname: a\ntitle:", true, "title"; "an unset title on the last line of an open block")]
fn a_repair_errs_where_v1_splits_a_key_line(text: &str, title: bool, key: &str) {
    let options = RepairOptions {
        title,
        ..RepairOptions::default()
    };
    let block = Frontmatter::new(text);
    let error = block.repair("n", "2026-01-02", options).err();
    assert_eq!(error, Some(RepairError::NoKeyLine(key.to_owned())));
}

/// Checks that a repair can reach a field even after repeated byte order marks.
#[test_case("---\nk: v\nname:\n---", false; "a name in a closed block")]
#[test_case("---\nk: v\ndesc:\n---", false; "a desc in a closed block")]
#[test_case("---\nk: v\ncreated:\n---", false; "a created in a closed block")]
#[test_case("---\nk: v\nupdated:\n---", false; "an updated in a closed block")]
#[test_case("---\nname: a\ntitle:", false; "an unset title kept in an open block")]
#[test_case("---\n\u{feff}\u{feff}\nname: a\n---", false; "a name below two marks in a closed block")]
#[test_case("---\n\u{feff}\u{feff}\u{feff}\nname: a\n---", false; "a name below three marks in a closed block")]
fn a_repair_writes_where_every_key_line_it_edits_holds_a_colon(text: &str, title: bool) {
    let options = RepairOptions {
        title,
        ..RepairOptions::default()
    };
    let block = Frontmatter::new(text);
    assert!(block.repair("n", "2026-01-02", options).is_ok());
}

/// Checks that one repair removes only the marks that open frontmatter lines.
#[test_case(""; "before the first field")]
#[test_case("\u{feff}\u{feff}\u{feff}"; "before both fields")]
fn a_repair_removes_repeated_byte_order_marks_in_one_pass(title_marks: &str) -> anyhow::Result<()> {
    let desc = "Keep \u{feff}this.";
    let body = "\n# Page\n\n\u{feff}\u{feff}Body.\n";
    let text = format!("---\n\u{feff}\u{feff}desc: {desc}\n{title_marks}title: Page\n---\n{body}");
    let (block, content) = wiki_format::parse_page(&text);
    let block = block.expect("the page has closed frontmatter");
    assert_eq!(block.desc()?.as_deref(), Some(desc));
    assert_eq!(block.title()?, "Page");

    let options = RepairOptions {
        order: true,
        ..RepairOptions::default()
    };
    let repaired = block.repair("page", "now", options)?;
    assert_eq!(
        wiki_format::render_page(&repaired, content),
        format!(
            "---\nname: page\ntitle: Page\ndesc: {desc}\ncreated: now\nupdated: now\n---\n{body}"
        )
    );
    assert_eq!(repaired.repair("page", "later", options)?, repaired);
    Ok(())
}

/// Checks that a restamp keeps marked comments and the document end byte for byte.
#[test_case("\n"; "LF")]
#[test_case("\r\n"; "CRLF")]
fn a_restamp_keeps_marked_comments_and_the_document_end(ending: &str) -> anyhow::Result<()> {
    let marks = "\u{feff}\u{feff}\u{feff}";
    let text = format!(
        "---\nname: page\nupdated: old\n{marks}# Keep my note\n{marks}...\n{marks}# Epilogue\n---"
    )
    .replace('\n', ending);
    let block = Frontmatter::new(text.as_str());
    assert_eq!(
        block.restamp_updated("now")?.as_str(),
        text.replace("old", "now")
    );
    Ok(())
}

/// Checks that a malformed neighbor still leaves just the winning stamp after a restamp.
#[test]
fn a_restamp_replaces_a_marked_stamp_under_the_line_grammar() -> anyhow::Result<()> {
    let text = "---\nname: [page\n\u{feff}\u{feff}updated: 2026-01-02T00:00:00Z\n---";
    let now = "2026-01-03T00:00:00Z";
    let restamped = Frontmatter::new(text).restamp_updated(now)?;
    assert_eq!(restamped.as_str().matches("updated:").count(), 1);
    assert_eq!(restamped.read_field("updated")?.as_deref(), Some(now));
    Ok(())
}

/// An open block's last line has no field span for either stamp writer.
#[test]
fn a_field_whose_key_line_holds_no_colon_fails_a_stamp() {
    let block = Frontmatter::new("---\nname: a\nupdated:");
    let field = block.field_text("updated").unwrap_or_default();
    assert!(!field.split('\n').next().unwrap_or_default().contains(':'));
    let no_key_line = Err(RepairError::NoKeyLine("updated".to_owned()));
    assert_eq!(block.restamp_updated("2026-01-02"), no_key_line);
    assert_eq!(block.fill_stamp("updated", "2026-01-02", None), no_key_line);
}
