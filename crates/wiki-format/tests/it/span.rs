//! Tests for the span of a field and the check that a repair keeps a block
//! whole: what the function differential cannot show.
//!
//! The differential holds each reader and the check to v1 on drawn blocks
//! and on every block of the corpora. These tests pin the rest: that no
//! text panics and every span is whole lines of its block, that a search the
//! backtracking engine cannot finish is an error of each reader and of the
//! check, and two tables that reach each path the differential holds, with
//! v1's answers.

use std::collections::BTreeMap;
use std::ops::Range;

use proptest::prelude::*;
use wiki_format::Frontmatter;

use crate::support::TestResult;

/// Returns the pieces a drawn block is made of: fences, the end of a
/// document, keys and their colons, quotes left open and closed, items,
/// comments, node properties, a flow mapping, indentation, characters of
/// every width in UTF-8, and whatever else a text holds.
fn block() -> impl Strategy<Value = String> {
    let marks = vec![
        "---\n",
        "\n---",
        "...\n",
        "\n",
        "\n",
        "\n  ",
        "name: ",
        "created: ",
        "desc: ",
        "k:",
        ": ",
        "- ",
        "#k: v",
        " # c",
        "\"",
        "'",
        "&a ",
        "!t ",
        "{",
        "}",
        "[",
        ",",
        "<<: {}",
        "? ",
    ];
    let others = vec!["a", "\u{e9}", "\u{4e2d}", "\u{1f600}", "\t"];
    let piece = prop_oneof![
        5 => prop::sample::select(marks).prop_map(str::to_owned),
        2 => prop::sample::select(others).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..24).prop_map(|pieces| pieces.concat())
}

/// Checks that `span` is whole lines of `text`: each end is the start of a
/// line or the end of the text.
fn whole_lines(text: &str, span: &Range<usize>) -> Result<(), TestCaseError> {
    for end in [span.start, span.end] {
        let starts_a_line = end == 0 || text.as_bytes().get(end - 1) == Some(&b'\n');
        prop_assert!(starts_a_line || end == text.len(), "{span:?} in {text:?}");
    }
    prop_assert!(span.start <= span.end, "{span:?} in {text:?}");
    Ok(())
}

proptest! {
    /// Checks that every reader takes any block and the check any two, that
    /// a field is whole lines of its block, that its text and its line are
    /// those of its span, that each key line is a line of the block, and
    /// that the end of a block opens a line of it.
    #[test]
    fn no_block_panics_and_every_field_is_whole_lines(text in block(), other in block()) {
        let block = Frontmatter::new(&text);
        for key in ["name", "created", "desc", "k", "a"] {
            let span = block.field_span(key)?;
            if let Some(span) = &span {
                whole_lines(&text, span)?;
            }
            let line = span.as_ref().map(|span| text[..span.start].matches('\n').count() + 1);
            prop_assert_eq!(block.field_text(key)?, span.map(|span| &text[span]));
            prop_assert_eq!(block.field_line(key)?, line);
        }
        let lines = text.split('\n').count();
        if let Some(keys) = block.key_at() {
            prop_assert!(keys.keys().all(|&line| line < lines), "{keys:?} in {text:?}");
        }
        let end = block.block_end();
        whole_lines(&text, &(end..end))?;
        let other = Frontmatter::new(&other);
        wiki_format::repair_breaks_frontmatter(&block, &other)?;
        wiki_format::repair_breaks_frontmatter(&other, &block)?;
        for field in text.split('\n') {
            wiki_format::folds_structure(field);
        }
    }
}

/// A block, a key, and the field v1 bounds for the key in the block, as
/// its span, its text and its line.
struct Spanned {
    name: &'static str,
    text: &'static str,
    key: &'static str,
    span: Option<Range<usize>>,
    field: Option<&'static str>,
    line: Option<usize>,
}

/// Checks each way v1 bounds a field, by the key lines a strict reader
/// composes and by the line grammar, against v1's answers.
#[test]
fn each_field_is_bounded_as_v1_bounds_it() -> TestResult {
    let ended = "---\nname: a\ndesc: \"two\nlines\"\ntags:\n- x\n...\n# c\n---";
    let open = "---\ntags:\n- x\n  # c\nname: [a,\n---";
    let rows = [
        Spanned {
            name: "a quoted scalar continued at column 0",
            text: ended,
            key: "desc",
            span: Some(12..30),
            field: Some("desc: \"two\nlines\"\n"),
            line: Some(3),
        },
        Spanned {
            name: "the last field, above the end of a document",
            text: ended,
            key: "tags",
            span: Some(30..40),
            field: Some("tags:\n- x\n"),
            line: Some(5),
        },
        Spanned {
            name: "a key the composed block lacks",
            text: ended,
            key: "title",
            span: None,
            field: None,
            line: None,
        },
        Spanned {
            name: "a quoted key",
            text: "---\n\"name\": a\n---",
            key: "name",
            span: Some(4..14),
            field: Some("\"name\": a\n"),
            line: Some(2),
        },
        Spanned {
            name: "the first of a key named twice",
            text: "---\nname: a\nname: b\n---",
            key: "name",
            span: Some(4..12),
            field: Some("name: a\n"),
            line: Some(2),
        },
        Spanned {
            name: "a flow mapping, which no line grammar reads",
            text: "---\n{name: a}\n---",
            key: "name",
            span: None,
            field: None,
            line: None,
        },
        Spanned {
            name: "the items and comments under a key with no value",
            text: open,
            key: "tags",
            span: Some(4..20),
            field: Some("tags:\n- x\n  # c\n"),
            line: Some(2),
        },
        Spanned {
            name: "an item under a key with properties and a comment",
            text: "---\ntags: &t # c\n- x\nname: [a,\n---",
            key: "tags",
            span: Some(4..21),
            field: Some("tags: &t # c\n- x\n"),
            line: Some(2),
        },
        Spanned {
            name: "an item under a key with a value, which is text",
            text: "---\ntags: v\n- x\n  more\nname: [a,\n---",
            key: "tags",
            span: Some(4..12),
            field: Some("tags: v\n"),
            line: Some(2),
        },
        Spanned {
            name: "a mapping indented as a whole",
            text: "---\n  name: a\n---",
            key: "name",
            span: None,
            field: None,
            line: None,
        },
    ];
    let mut wrong = Vec::new();
    for row in &rows {
        let block = Frontmatter::new(row.text);
        let read = (
            block.field_span(row.key)?,
            block.field_text(row.key)?,
            block.field_line(row.key)?,
        );
        if read != (row.span.clone(), row.field, row.line) {
            wrong.push(row.name);
        }
    }
    assert_eq!(wrong, Vec::<&str>::new());
    Ok(())
}

/// Checks the key lines and the end of a block v1 names: the composed key
/// lines of a mapping a writer can address, none for a block that is no
/// mapping, the line grammar's otherwise, and the end of a document above
/// the closing fence.
#[test]
fn key_lines_and_the_end_of_a_block_are_v1s() {
    let named = BTreeMap::from([(1, "name")]);
    let rows = [
        ("---\nname: a\n# c\n...\n# d\n---", Some(named.clone()), 16),
        ("---\njust text\n---", Some(BTreeMap::new()), 14),
        ("---\n{name: a}\n---", None, 14),
        ("---\n---", None, 4),
        ("---\nname: [\n---", None, 12),
        ("---\nname: a\n---", Some(named), 12),
    ];
    let wrong: Vec<&str> = rows
        .iter()
        .filter(|(text, keys, end)| {
            let block = Frontmatter::new(text);
            (block.key_at(), block.block_end()) != (keys.clone(), *end)
        })
        .map(|(text, _, _)| *text)
        .collect();
    assert_eq!(wrong, Vec::<&str>::new());
}

/// A block as a repair read it, the block it wrote, and whether v1 calls
/// the repair one that breaks the block.
struct Repair {
    name: &'static str,
    before: &'static str,
    after: &'static str,
    breaks: bool,
}

/// Checks each rule by which v1 calls a repair one that breaks a block,
/// against v1's answers.
#[test]
fn each_rule_of_a_breaking_repair_is_v1s() -> TestResult {
    let repaired = "---\nname: N\ndesc: D.\ncreated: C\nupdated: U\n---";
    let rows = [
        Repair {
            name: "a field added to a sound block",
            before: repaired,
            after: "---\nname: N\ndesc: D.\ncreated: C\nupdated: U\ntitle: T\n---",
            breaks: false,
        },
        Repair {
            name: "a sound block made one the reader rejects",
            before: repaired,
            after: "---\nname: N\ndesc: D.\ncreated: C\nupdated: U\nname: y\n---",
            breaks: true,
        },
        Repair {
            name: "a rejected block left rejected",
            before: "---\nname: [a\n---",
            after: "---\nname: [b\n---",
            breaks: false,
        },
        Repair {
            name: "a rejected block repaired whole",
            before: "---\nname: A: b\n---",
            after: "---\nname: A: b\nname: N\ndesc: D.\ncreated: C\nupdated: U\n---",
            breaks: false,
        },
        Repair {
            name: "a key the line grammar read and the repair lost",
            before: "---\nname: [a\nnote: x\n---",
            after: repaired,
            breaks: true,
        },
        Repair {
            name: "an unset title the repair removed",
            before: "---\nname: [a\ntitle: null\n---",
            after: repaired,
            breaks: false,
        },
        Repair {
            name: "a key line folded into a quoted name",
            before: "---\nname: \"p\ndesc: D.\nx: y\"\ndesc: d\ncreated: c\nupdated: u\n---",
            after: repaired,
            breaks: true,
        },
        Repair {
            name: "an item folded into a single-quoted stamp",
            before: "---\ncreated: 'p\n- item'\n---",
            after: repaired,
            breaks: true,
        },
        Repair {
            name: "a key line folded behind node properties",
            before: "---\nname: !t \"p\nk: v\"\n---",
            after: repaired,
            breaks: true,
        },
        Repair {
            name: "a comment after a value its key line closes",
            before: "---\nname: \"p\" # c\n#k: v\n---",
            after: repaired,
            breaks: false,
        },
        Repair {
            name: "a key line after the line that closes the value",
            before: "---\nname: \"p\n  two\"\n#k: v\ndesc: d\n---",
            after: repaired,
            breaks: false,
        },
        Repair {
            name: "a block that is no mapping",
            before: "---\njust text\n---",
            after: repaired,
            breaks: false,
        },
        Repair {
            name: "a mapping no writer can address",
            before: "---\n<<: {}\nname: \"v\"\n---",
            after: repaired,
            breaks: false,
        },
    ];
    let mut wrong = Vec::new();
    for row in &rows {
        let before = Frontmatter::new(row.before);
        let after = Frontmatter::new(row.after);
        if wiki_format::repair_breaks_frontmatter(&before, &after)? != row.breaks {
            wrong.push(row.name);
        }
    }
    assert_eq!(wrong, Vec::<&str>::new());
    Ok(())
}

/// Checks that a search of the line grammar the backtracking engine cannot
/// finish is an error of each reader, and of the check where it scans the
/// field of a quoted name, and that a block whose key lines a strict reader
/// composes is read with no search at all.
#[test]
fn a_search_past_the_engines_stack_is_an_error() {
    let properties = "&x ".repeat(600_000);
    let unaddressable = format!("---\n<<: {{}}\nk: \"\n{properties}a\"\nname: \"v\"\n---");
    let block = Frontmatter::new(&unaddressable);
    assert!(block.is_unaddressable());
    assert!(block.field_span("name").is_err());
    assert!(block.field_text("name").is_err());
    assert!(block.field_line("name").is_err());
    let repaired = Frontmatter::new("---\nname: N\ndesc: D.\ncreated: C\nupdated: U\n---");
    assert!(wiki_format::repair_breaks_frontmatter(&block, &repaired).is_err());
    let addressable = format!("---\nk: \"\n{properties}a\"\nname: \"v\"\n---");
    let block = Frontmatter::new(&addressable);
    assert_eq!(block.field_line("name").ok(), Some(Some(4)));
}
