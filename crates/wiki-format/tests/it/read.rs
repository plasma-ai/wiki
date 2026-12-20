//! Tests for the readers of a block's fields: what the function differential
//! cannot show.
//!
//! The differential holds each reader to v1 on drawn blocks and on every
//! block of the corpora, through the composed block and through the line
//! grammar. These tests pin that no block, key or line makes a reader panic,
//! including the lines v1 reads past the end of, but for the one input
//! `is_unset_field` states it panics on, each branch of the line grammar's
//! reader and the answers the draws seldom reach, with v1's answers, and the
//! longest key a block composes.

use proptest::prelude::*;
use wiki_format::Frontmatter;
use wiki_format::LineKey;
use wiki_format::ReadFieldError;

use crate::support;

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
        let block = Frontmatter::new(text.as_str());
        support::ran((block.name(), block.title(), block.desc(), block.category()));
        support::ran((block.comment_cuts_desc(), block.scalar_fields(), block.line_keys()));
        for key in KEYS {
            support::ran((block.read_field(key), block.read_field_lines(key)));
            support::ran((block.is_collection_field(key), block.quoted_controls(key)));
            // A key with a line break is the input it states it panics on.
            if !key.contains('\n') {
                support::ran(block.is_unset_field(key));
            }
        }
        let lines: Vec<&str> = text.split('\n').collect();
        for line in &lines {
            for key in [LineKey::Grammar, LineKey::Unkeyed, LineKey::Composed("name")] {
                support::ran(wiki_format::field_value(line, key));
            }
            support::ran(wiki_format::join_lines(line));
        }
        let given = &lines[..cut.min(lines.len())];
        let ranges = block.field_line_ranges(given, &KEYS);
        prop_assert!(
            ranges.iter().all(|&line| line >= 2 && line <= given.len()),
            "{ranges:?} of {} lines", given.len()
        );
    }
}

/// A block the strict reader rejects, a key, and the value v1's line grammar
/// reads for the key.
struct Read {
    name: &'static str,
    text: &'static str,
    key: &'static str,
    value: Option<&'static str>,
}

/// Checks each branch by which the line grammar reads a field of a block the
/// strict reader rejects, against v1's answers. An open flow collection on
/// the last line makes each block one the reader rejects.
#[test]
fn each_branch_of_the_line_grammar_reads_as_v1_reads() {
    let rows = [
        Read {
            name: "a quoted value closed on its key line, a comment after it",
            text: "---\ndesc: \"a\" # c\nx: [\n---",
            key: "desc",
            value: Some("a"),
        },
        Read {
            name: "a quoted value a key line ends before its close",
            text: "---\ndesc: \"a\n  b\nname: c\nx: [\n---",
            key: "desc",
            value: Some("\"a b"),
        },
        Read {
            name: "a quoted value whose quote closes no line",
            text: "---\ndesc: \"a\n  b\n  c\" d\nx: [\n---",
            key: "desc",
            value: Some("\"a b c\" d"),
        },
        Read {
            name: "a flow collection a key line ends before its close",
            text: "---\ntags: [a,\nname: b\nx: [\n---",
            key: "tags",
            value: Some("[a,"),
        },
        Read {
            name: "a bare key over a quoted value closed on its line",
            text: "---\ndesc:\n  \"a\" # c\nx: [\n---",
            key: "desc",
            value: Some("a"),
        },
        Read {
            name: "a literal block with an indentation indicator",
            text: "---\ndesc: |2\n   x\n  y\nx: [\n---",
            key: "desc",
            value: Some("x\ny"),
        },
        Read {
            name: "a folded block",
            text: "---\ndesc: >\n  a\n  b\nx: [\n---",
            key: "desc",
            value: Some("a b"),
        },
    ];
    let mut wrong = Vec::new();
    for row in &rows {
        let block = Frontmatter::new(row.text);
        let read = (block.read_field_lines(row.key), block.read_field(row.key));
        let value = row.value.map(str::to_owned);
        if read != (value.clone(), Ok(value.map(Into::into))) {
            wrong.push(row.name);
        }
    }
    assert_eq!(wrong, Vec::<&str>::new());
}

/// Checks how a collection reads in a flow mapping and in an open block,
/// and that a comment marker inside a quoted description is text.
#[test]
fn collections_and_a_quoted_desc_read_as_written() {
    assert!(!Frontmatter::new("---\ntags: [x]\n---").is_unset_field("tags"));
    assert_eq!(
        Frontmatter::new("---\n{tags: [x]}\n---").read_field("tags"),
        Ok(None)
    );
    assert!(!Frontmatter::new("---\ndesc: 'a # b'\n---").comment_cuts_desc());
    let open = |key: &str| Frontmatter::new(format!("---\n{key}: [x]"));
    let no_key_line = |key: &str| ReadFieldError::NoKeyLine(key.to_owned());
    assert_eq!(open("tags").read_field("tags"), Err(no_key_line("tags")));
    assert_eq!(open("name").name(), Err(no_key_line("name")));
    assert_eq!(open("title").title(), Err(no_key_line("title")));
    assert_eq!(open("desc").desc(), Err(no_key_line("desc")));
    assert_eq!(open("category").category(), Err(no_key_line("category")));
}

/// Checks that marked comments neither cut the description nor add a tag.
#[test]
fn marked_comments_stay_out_of_field_values() -> anyhow::Result<()> {
    let marks = "\u{feff}\u{feff}\u{feff}";
    let block = Frontmatter::new(format!(
        "---\ndesc: Kiwi\n{marks}  # note\ntags: [orbit]\n{marks}# private\n---"
    ));
    assert!(!block.comment_cuts_desc());
    assert_eq!(block.read_field("tags")?.as_deref(), Some("[orbit]"));
    Ok(())
}

/// Checks that a malformed neighbor leaves marked field values readable.
#[test]
fn the_line_grammar_reads_marked_fields() -> anyhow::Result<()> {
    let marks = "\u{feff}\u{feff}";
    let block = Frontmatter::new(format!(
        "---\nname: [page\n{marks}desc: Kiwi\n{marks}title: Fruit\n---"
    ));
    assert_eq!(block.desc()?.as_deref(), Some("Kiwi"));
    assert_eq!(block.title()?, "Fruit");
    Ok(())
}

/// Checks that the longest key a block composes, a simple key of 1,024
/// characters, each of four bytes, reads its value through the line grammar
/// and through a line the composed block names as its key line.
#[test]
fn the_longest_key_a_block_composes_reads_its_value() {
    let key = "\u{1F600}".repeat(1024);
    let line = format!("{key}: v");
    let block = Frontmatter::new(format!("---\n{line}\n---\n"));
    assert_eq!(block.read_field_lines(&key), Some("v".to_owned()));
    assert_eq!(
        wiki_format::field_value(&line, LineKey::Composed(&key)),
        "v"
    );
}
