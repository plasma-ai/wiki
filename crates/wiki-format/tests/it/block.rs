//! Tests for what a strict reader composes from a block: what the function
//! differential cannot show.
//!
//! The differential holds every part of a composed block to v1 on drawn
//! blocks and on every block of the corpora. These tests pin the rest: that
//! no text panics and every line a block names is a line of its text, both
//! sides of the bound on nesting, what a line is counted from and which line
//! a key names, that a text nests as deep as it likes where the bound counts
//! no level, and that the clones of a value share what is composed. Two
//! tables reach each form of a finding and each line the bound reads past,
//! with v1's answers, so the suite meets every path the differential holds.

use std::ptr;
use std::thread;

use proptest::prelude::*;
use wiki_format::Block;
use wiki_format::BlockIssue;
use wiki_format::BlockKind;
use wiki_format::Frontmatter;
use wiki_format::IssueCause;
use wiki_format::KeyLine;

/// The deepest nesting of collections a block is read with.
const MAX_NESTING: usize = 100;

/// Returns the pieces a drawn block is made of: fences, keys with their
/// colons, quotes with escapes, flow brackets, indicators, anchors, aliases
/// and tags, block scalar headers, a byte order mark, the characters a YAML
/// parser alone breaks a line at, one it refuses, and whatever else a text
/// holds.
fn block() -> impl Strategy<Value = String> {
    let marks = vec![
        "---",
        "---\n",
        "\n---",
        "...",
        "\n",
        "\n",
        "\n  ",
        "name: ",
        "k: ",
        "k:",
        ": ",
        "? ",
        "- ",
        "[",
        "]",
        "{",
        "}",
        ", ",
        "#",
        " # c",
        "\"",
        "'",
        "\\",
        "\\x4",
        "\\u00e9",
        "&a ",
        "*a",
        "*b",
        "!!str ",
        "!<%C0%80> ",
        "! ",
        "<<",
        "|\n  ",
        ">-\n ",
        "%YAML 1.1\n",
        " ",
        "\t",
        "\r",
        "v",
        "\u{feff}",
        "\u{85}",
        "\u{2028}",
        "\u{2029}",
        "\u{1}",
        "\u{e9}",
        "\u{4e2d}",
        "\u{1f600}",
    ];
    let piece = prop_oneof![
        8 => prop::sample::select(marks).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..24).prop_map(|pieces| pieces.concat())
}

proptest! {
    /// Checks that any text composes, that every finding names a line of the
    /// text in order, that every key line names a line of the text, in order
    /// where the block composes a mapping, and that a value composes what its
    /// text does.
    #[test]
    fn no_text_panics_and_every_line_is_a_line_of_the_text(text in block()) {
        let composed = Block::compose(&text);
        let lines = text.split('\n').count();
        for issue in &composed.issues {
            prop_assert!((1..=lines + 1).contains(&issue.line), "{issue:?} in {text:?}");
        }
        prop_assert!(composed.issues.is_sorted_by_key(|issue| issue.line));
        for key in &composed.keys {
            prop_assert!(key.line < lines, "{key:?} in {text:?}");
        }
        if composed.kind == BlockKind::Mapping {
            prop_assert!(composed.keys.is_sorted_by(|above, below| above.line < below.line));
        }
        let value = Frontmatter::new(&text);
        prop_assert_eq!(value.block(), &composed);
        for line in text.split('\n') {
            wiki_format::continues_a_scalar(line);
        }
        if let Some(deep) = wiki_format::nested_too_deep(&text) {
            prop_assert!(deep < lines);
        }
    }
}

/// A form that nests collections: the text that opens a level, and the text
/// that closes it.
struct Nesting {
    name: &'static str,
    opened: &'static str,
    closed: &'static str,
}

/// The forms of nesting the bound counts.
const NESTINGS: [Nesting; 3] = [
    Nesting {
        name: "flow sequence",
        opened: "[",
        closed: "]",
    },
    Nesting {
        name: "sequence items",
        opened: "- ",
        closed: "",
    },
    Nesting {
        name: "explicit keys",
        opened: "? ",
        closed: "",
    },
];

/// Returns a block whose collections nest to `depth` on its last line, in
/// one of the forms that nest.
fn nest(nesting: &Nesting, depth: usize) -> String {
    format!(
        "---\nname: page\nk:\n  {}x{}\n---",
        nesting.opened.repeat(depth),
        nesting.closed.repeat(depth)
    )
}

/// Checks that collections nested to the bound are read, and that one level
/// more is refused on the line that holds it, before any reader meets it.
#[test]
fn nesting_is_read_to_the_bound_and_refused_one_level_past_it() {
    let refusal = vec![BlockIssue {
        line: 4,
        reason: "collections nested deeper than 100 levels".to_owned(),
        cause: IssueCause::Parse,
    }];
    let wrong: Vec<&str> = NESTINGS
        .iter()
        .filter(|nesting| {
            let read = Block::compose(&nest(nesting, MAX_NESTING));
            let refused = Block::compose(&nest(nesting, MAX_NESTING + 1));
            !read.issues.is_empty()
                || read.kind != BlockKind::Mapping
                || refused.kind != BlockKind::Invalid
                || !refused.fields.is_empty()
                || refused.issues != refusal
        })
        .map(|nesting| nesting.name)
        .collect();
    assert_eq!(wrong, Vec::<&str>::new());
}

/// A block with the one finding a strict reader raises on it.
struct Finding {
    name: &'static str,
    text: String,
    issue: BlockIssue,
}

impl Finding {
    fn new(name: &'static str, text: &str, line: usize, reason: &str, cause: IssueCause) -> Self {
        Self {
            name,
            text: text.to_owned(),
            issue: BlockIssue {
                line,
                reason: reason.to_owned(),
                cause,
            },
        }
    }
}

/// Checks each error of the composer, each turn of the line a misplaced
/// colon is named on, and a body that a byte order mark opens, against the
/// finding v1 raises.
#[test]
fn each_form_of_a_finding_is_raised_as_v1_raises_it() {
    let parse = IssueCause::Parse;
    let mapping_values = "mapping values are not allowed in this context";
    let rows = [
        Finding::new(
            "undefined alias",
            "---\nname: *a\n---",
            2,
            "found undefined alias",
            parse,
        ),
        Finding::new(
            "duplicate anchor",
            "---\na: &x 1\nb: &x 2\n---",
            3,
            "found duplicate anchor (first at line 2)",
            parse,
        ),
        Finding::new(
            "second document",
            "---\na: 1\n---\nb: 2\n---",
            3,
            "expected a single document in the stream, but found another document",
            parse,
        ),
        Finding::new(
            "colon in the value under a key",
            "---\nk: a\n  b: c\n---",
            3,
            mapping_values,
            parse,
        ),
        Finding::new(
            "colon after a key on its line",
            "---\na: b: c\n---",
            2,
            mapping_values,
            parse,
        ),
        Finding::new(
            "colon in a scalar under a comment",
            "---\n# c\nslip\n  b: c\n---",
            3,
            mapping_values,
            parse,
        ),
        Finding::new(
            "body a byte order mark opens",
            "---\n\u{feff}\u{feff}name: a\nname: b\n---",
            2,
            "duplicate key 'name' (first at line 2)",
            IssueCause::DuplicateKey,
        ),
    ];
    let wrong: Vec<&str> = rows
        .iter()
        .filter(|row| Block::compose(&row.text).issues != [row.issue.clone()])
        .map(|row| row.name)
        .collect();
    assert_eq!(wrong, Vec::<&str>::new());
}

/// A body with the line where v1 finds its collections nested too deep.
struct Depth {
    name: &'static str,
    body: String,
    deep: Option<usize>,
}

/// Checks the lines the bound reads past, the body of a block scalar and a
/// value that continues below its key, and a flow collection open across
/// lines, against the line v1 answers.
#[test]
fn nesting_is_counted_across_the_lines_v1_counts_it_on() {
    let opened = "[".repeat(MAX_NESTING);
    let closed = "]".repeat(MAX_NESTING);
    let rows = [
        Depth {
            name: "body of a block scalar",
            body: format!("k: |\n  {opened}[\n"),
            deep: None,
        },
        Depth {
            name: "value continued below its key",
            body: format!("k: v\n  {opened}[\n"),
            deep: None,
        },
        Depth {
            name: "flow collection open across lines",
            body: format!("k: [\n  a,\n  {opened}x{closed}]\n"),
            deep: Some(2),
        },
        Depth {
            name: "flow collection closed above the bound",
            body: format!("k: [\n  a]\nj: {opened}x{closed}\n"),
            deep: None,
        },
    ];
    let wrong: Vec<&str> = rows
        .iter()
        .filter(|row| wiki_format::nested_too_deep(&row.body) != row.deep)
        .map(|row| row.name)
        .collect();
    assert_eq!(wrong, Vec::<&str>::new());
}

/// Checks what a line is counted from: a key line from 0 at the first fence
/// of the block, and a finding from 1 there. A line ends at a newline alone,
/// so a character that only a YAML parser breaks a line at moves no line,
/// and neither does a character of several bytes.
#[test]
fn key_line_counts_from_zero_at_the_fence_and_a_finding_from_one() {
    let text = "---\n# \u{e9}\u{4e2d}\u{1f600}\nname: \"a\u{85}b\u{2028}c\u{2029}d\"\ndesc: x\nname: y\n---";
    let block = Block::compose(text);
    let lines: Vec<(Option<&str>, usize)> = block
        .keys
        .iter()
        .map(|KeyLine { key, line }| (key.as_deref(), *line))
        .collect();
    assert_eq!(
        lines,
        [(Some("name"), 2), (Some("desc"), 3), (Some("name"), 4)]
    );
    let [issue] = block.issues.as_slice() else {
        panic!(
            "a key named twice should give one finding: {:?}",
            block.issues
        );
    };
    assert_eq!(issue.line, 5);
    assert_eq!(issue.reason, "duplicate key 'name' (first at line 3)");
    assert_eq!(issue.cause, IssueCause::DuplicateKey);

    let unfenced = Block::compose("name: x\nname: y");
    assert_eq!(unfenced.keys.first().map(|key| key.line), Some(0));
    assert_eq!(unfenced.issues.first().map(|issue| issue.line), Some(2));
}

/// Checks that a key that is an alias of the root names the root's line,
/// above the keys before it, as v1 lists it: the root is not yet reached when
/// the walk of the keys meets the alias.
#[test]
fn alias_of_the_root_as_a_key_names_the_root_line() {
    let block = Block::compose("---\n&r\na: 1\n*r : 2\n---");
    assert_eq!(block.kind, BlockKind::Invalid);
    let lines: Vec<(Option<&str>, usize)> = block
        .keys
        .iter()
        .map(|KeyLine { key, line }| (key.as_deref(), *line))
        .collect();
    assert_eq!(lines, [(Some("a"), 2), (None, 1)]);
}

/// Checks that a mapping nested by indentation alone composes however deep
/// it goes: the composer holds the collections that are open in a list of
/// its own, and a composed block drops no node inside another.
#[test]
fn mapping_nested_by_indentation_composes_at_any_depth() {
    let depth = 2_000;
    let mut text = String::from("---\n");
    for level in 0..depth {
        text.push_str(&" ".repeat(level));
        text.push_str("a:\n");
    }
    text.push_str(&" ".repeat(depth));
    text.push_str("x\n---");
    let block = Block::compose(&text);
    assert_eq!(block.kind, BlockKind::Mapping);
    assert!(block.issues.is_empty(), "{:?}", block.issues);
    assert_eq!(block.keys.len(), 1);
}

/// Checks that a flow mapping opened on each line behind a key the line
/// grammar reads, `{a: ` on a line of its own, composes at a depth no
/// interpreter's stack refuses. This states what the engine does for nesting
/// the bound does not count, so it is the test that changes if the bound
/// comes to count it.
#[test]
fn flow_mapping_opened_behind_a_key_on_each_line_passes_the_bound() {
    let depth = 3_000;
    let text = format!("---\n{}x{}\n---", "{a: \n".repeat(depth), "}".repeat(depth));
    let block = Block::compose(&text);
    assert_eq!(block.kind, BlockKind::Mapping);
    assert!(block.issues.is_empty(), "{:?}", block.issues);
    assert_eq!(block.fields.len(), 1);
    assert!(block.keys.is_empty());
}

/// Checks that the clones of a value share the one block composed from
/// their text, whichever of them is read first and on whichever thread, and
/// that two values wrapped apart compose blocks that are equal.
#[test]
fn clones_share_the_block_composed_from_their_text() {
    let text = "---\nname: page\ntags: [a, b]\n---";
    let read = Frontmatter::new(text);
    let kept = read.clone();
    let elsewhere = thread::scope(|scope| {
        let reader = scope.spawn(|| ptr::from_ref(kept.block()).addr());
        reader.join().expect("a reader of a block should not panic")
    });
    assert_eq!(elsewhere, ptr::from_ref(read.block()).addr());
    assert!(ptr::eq(read.clone().block(), read.block()));
    let apart = Frontmatter::new(text);
    assert!(!ptr::eq(apart.block(), read.block()));
    assert_eq!(apart.block(), read.block());
}
