//! Tests for the span of a field and the check that a repair keeps a block
//! whole: what the function differential cannot show.
//!
//! The differential holds each reader and the check to v1 on drawn blocks
//! and on every block of the corpora. These tests pin the rest: that no
//! text panics and every span is whole lines of its block, that a block of a
//! megabyte line is read as v1 reads it, and tables that reach each path the
//! differential holds, with v1's answers.

use std::collections::BTreeMap;
use std::ops::Range;
use std::time::Duration;
use std::time::Instant;

use proptest::prelude::*;
use wiki_format::Frontmatter;

use crate::support;

/// How long a check of a block may take where it takes time linear in the
/// block's keys.
const DEADLINE: Duration = Duration::from_secs(10);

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
        let block = Frontmatter::new(text.as_str());
        for key in ["name", "created", "desc", "k", "a"] {
            let span = block.field_span(key);
            if let Some(span) = &span {
                whole_lines(&text, span)?;
            }
            let line = span.as_ref().map(|span| text[..span.start].matches('\n').count() + 1);
            prop_assert_eq!(block.field_text(key), span.map(|span| &text[span]));
            prop_assert_eq!(block.field_line(key), line);
        }
        let lines = text.split('\n').count();
        if let Some(keys) = block.key_at() {
            prop_assert!(keys.keys().all(|&line| line < lines), "{keys:?} in {text:?}");
        }
        let end = block.block_end();
        whole_lines(&text, &(end..end))?;
        let other = Frontmatter::new(other);
        support::ran(wiki_format::repair_breaks_frontmatter(&block, &other));
        support::ran(wiki_format::repair_breaks_frontmatter(&other, &block));
        for field in text.split('\n') {
            support::ran(wiki_format::folds_structure("k", field));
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
fn each_field_is_bounded_as_v1_bounds_it() {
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
            block.field_span(row.key),
            block.field_text(row.key),
            block.field_line(row.key),
        );
        if read != (row.span.clone(), row.field, row.line) {
            wrong.push(row.name);
        }
    }
    assert_eq!(wrong, Vec::<&str>::new());
}

/// A block, the key lines v1 names in it, and the end of the block v1
/// names.
struct Ended {
    name: &'static str,
    text: &'static str,
    keys: Option<BTreeMap<usize, &'static str>>,
    end: usize,
}

/// Checks the key lines and the end of a block v1 names: the composed key
/// lines of a mapping a writer can address, none for a block that is no
/// mapping, the line grammar's otherwise, and the end of a document above
/// the closing fence.
#[test]
fn key_lines_and_the_end_of_a_block_are_v1s() {
    let named = BTreeMap::from([(1, "name")]);
    let rows = [
        Ended {
            name: "a mapping that ends its document above comments",
            text: "---\nname: a\n# c\n...\n# d\n---",
            keys: Some(named.clone()),
            end: 16,
        },
        Ended {
            name: "a block that is no mapping",
            text: "---\njust text\n---",
            keys: Some(BTreeMap::new()),
            end: 14,
        },
        Ended {
            name: "a flow mapping",
            text: "---\n{name: a}\n---",
            keys: None,
            end: 14,
        },
        Ended {
            name: "an empty block",
            text: "---\n---",
            keys: None,
            end: 4,
        },
        Ended {
            name: "a block the reader rejects",
            text: "---\nname: [\n---",
            keys: None,
            end: 12,
        },
        Ended {
            name: "a mapping a writer can address",
            text: "---\nname: a\n---",
            keys: Some(named),
            end: 12,
        },
    ];
    let mut wrong = Vec::new();
    for row in &rows {
        let block = Frontmatter::new(row.text);
        if (block.key_at(), block.block_end()) != (row.keys.clone(), row.end) {
            wrong.push(row.name);
        }
    }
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
fn each_rule_of_a_breaking_repair_is_v1s() {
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
        if wiki_format::repair_breaks_frontmatter(&before, &after) != Ok(row.breaks) {
            wrong.push(row.name);
        }
    }
    assert_eq!(wrong, Vec::<&str>::new());
}

/// A block of one line of about a megabyte that the line grammar reads,
/// the line of the file v1 reads its field of `name` on, and whether v1
/// calls a repair of it one that breaks it.
struct Megabyte {
    name: &'static str,
    text: String,
    line: usize,
    breaks: bool,
}

/// Checks that each reader and the check read a block of a megabyte line
/// as v1 reads it, by the line grammar's search of the whole block. A line
/// that opens with `&` or `!` and runs for about a million characters runs
/// the backtracking engine out of its stack, so this pins that the extent
/// patterns stay on the automaton.
#[test]
fn a_block_of_a_megabyte_line_is_read_as_v1_reads_it() {
    let properties = "&x ".repeat(500_000);
    let token = format!("!{}", "x".repeat(1_000_000));
    let rows = [
        Megabyte {
            name: "node properties in a quote of a mapping no writer can address",
            text: format!("---\n<<: {{}}\nk: \"\n{properties}a\"\nname: \"v\"\n---"),
            line: 5,
            breaks: false,
        },
        Megabyte {
            name: "node properties in a block the reader rejects",
            text: format!("---\nk: [\n{properties}a\nname: v\n---"),
            line: 4,
            breaks: true,
        },
        Megabyte {
            name: "a tag of a million characters in a block the reader rejects",
            text: format!("---\nk: [\n{token}\nname: v\n---"),
            line: 4,
            breaks: true,
        },
        Megabyte {
            name: "node properties before the key",
            text: format!("---\nk: [\n{properties}name: v\n---"),
            line: 3,
            breaks: true,
        },
    ];
    let repaired = Frontmatter::new("---\nname: N\ndesc: D.\ncreated: C\nupdated: U\n---");
    let mut wrong = Vec::new();
    for row in &rows {
        let block = Frontmatter::new(row.text.as_str());
        let breaks = wiki_format::repair_breaks_frontmatter(&block, &repaired);
        if block.field_line("name") != Some(row.line) || breaks != Ok(row.breaks) {
            wrong.push(row.name);
        }
    }
    assert_eq!(wrong, Vec::<&str>::new());
}

/// Checks that the check of a repair of a block the reader rejects takes
/// time linear in the keys the line grammar reads: a block of a hundred
/// thousand keys is checked in well under the deadline, where a search of
/// the written fields for each key takes most of a minute.
#[test]
fn a_rejected_block_of_many_keys_is_checked_in_linear_time() {
    let keys: String = (0..100_000).map(|key| format!("k{key}: v\n")).collect();
    let block = |name: &str, keys: &str| {
        Frontmatter::new(format!(
            "---\nname: {name}\ndesc: d.\n{keys}created: c\nupdated: u\n---"
        ))
    };
    let before = block("a: b", &keys);
    let kept = block("N", &keys);
    let lost = block("N", keys.strip_suffix("k99999: v\n").unwrap_or_default());
    // The blocks compose before the clock starts, so only the check is
    // timed.
    for frontmatter in [&before, &kept, &lost] {
        frontmatter.block();
    }
    let begun = Instant::now();
    assert_eq!(
        wiki_format::repair_breaks_frontmatter(&before, &kept),
        Ok(false)
    );
    assert_eq!(
        wiki_format::repair_breaks_frontmatter(&before, &lost),
        Ok(true)
    );
    assert!(begun.elapsed() < DEADLINE, "{:?}", begun.elapsed());
}
