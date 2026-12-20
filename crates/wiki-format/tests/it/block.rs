//! Tests for what a strict reader composes from a block: what the function
//! differential cannot show.
//!
//! The differential holds every part of a composed block to v1 on drawn
//! blocks and on every block of the corpora. These tests pin the rest: that
//! no text panics and every line a block names is a line of its text, both
//! sides of the bound on nesting, what a line is counted from and which line
//! a key names, where the count of the bound goes on past a text that is no
//! UTF-8 and where it ends, and that the clones of a value share what is
//! composed.
//! Two tables reach each form of a finding and each shape the bound counts
//! or reads past, with v1's answers, so the suite meets every path the
//! differential holds.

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
        let value = Frontmatter::new(text.as_str());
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
const NESTINGS: [Nesting; 4] = [
    Nesting {
        name: "flow sequence",
        opened: "[",
        closed: "]",
    },
    Nesting {
        name: "flow mapping",
        opened: "{a: ",
        closed: "}",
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
            "two byte order marks before the first key",
            "---\n\u{feff}\u{feff}name: a\nname: b\n---",
            3,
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

/// A body below the name of a block, with the line of the file where v1
/// finds its collections nested too deep, or `None` where v1 reads it.
struct Depth {
    name: &'static str,
    body: String,
    line: Option<usize>,
}

impl Depth {
    fn new(name: &'static str, body: String, line: Option<usize>) -> Self {
        Self { name, body, line }
    }
}

/// Checks the bound on each shape v1 counts a level of, at the bound and
/// past it, and on each text v1 counts none in, against the one finding v1
/// raises or the none: a collection past the bound whatever spells it and
/// whatever key stands above it, a block that nests to the bound, and
/// brackets and dashes that a scalar or a comment holds.
#[test]
fn nesting_is_counted_in_every_shape_v1_counts_it_in() {
    let bound = MAX_NESTING;
    let deep = bound + 1;
    let past_cap = 1_001;
    let sequence = |depth: usize| format!("{}x{}", "[".repeat(depth), "]".repeat(depth));
    let mapping = |depth: usize| format!("{}x{}", "{a: ".repeat(depth), "}".repeat(depth));
    let on_each_line = |indent: &str, depth: usize| {
        let opened = format!("{indent}{{a: \n").repeat(depth);
        format!("{opened}{indent}x{}", "}".repeat(depth))
    };
    let indented = |levels: usize| {
        let keys: Vec<String> = (0..levels)
            .map(|level| format!("{}k{level}:", " ".repeat(level)))
            .collect();
        keys.join("\n")
    };
    let block_body = |indent: &str| vec![format!("{indent}[ x"); deep].join("\n");
    let brackets = "[".repeat(deep);
    let items = "- ".repeat(deep);
    let rows = [
        // A collection past the bound, whatever its shape or the key above
        // it.
        Depth::new(
            "flow sequence",
            format!("desc: {}", sequence(deep)),
            Some(3),
        ),
        Depth::new("flow mapping", format!("desc: {}", mapping(deep)), Some(3)),
        Depth::new("item chain", format!("tags:\n{items}x"), Some(4)),
        Depth::new(
            "explicit key chain",
            format!("tags:\n  {}x", "? ".repeat(deep)),
            Some(4),
        ),
        Depth::new(
            "apostrophe before deep",
            format!("desc: rock 'n roll\ntags: {}", sequence(deep)),
            Some(4),
        ),
        Depth::new(
            "flow mapping opened on each line",
            format!("desc:\n{}", on_each_line("  ", deep)),
            Some(3 + deep),
        ),
        Depth::new(
            "flow mapping opening its line",
            format!("desc:\n  {}", mapping(deep)),
            Some(4),
        ),
        Depth::new(
            "anchored flow mapping opening its line",
            format!("desc:\n  &k {}", mapping(deep)),
            Some(4),
        ),
        Depth::new(
            "flow sequence as explicit key",
            format!("? {}", sequence(deep)),
            Some(3),
        ),
        Depth::new(
            "flow sequence under a later key of an item",
            format!("tags:\n- k: v\n  l: {}", sequence(deep)),
            Some(5),
        ),
        // The item's sequence and mapping are two of the levels.
        Depth::new(
            "flow mapping opened on each line under a later key of an item",
            format!("tags:\n- k: v\n  l:\n{}", on_each_line("    ", deep)),
            Some(5 + deep - 2),
        ),
        Depth::new(
            "flow sequence of bound depth under a later key of an item",
            format!("tags:\n- k: v\n  l: {}", sequence(bound)),
            Some(5),
        ),
        Depth::new(
            "flow sequence of bound depth under an item",
            format!("tags:\n- {}", sequence(bound)),
            Some(4),
        ),
        Depth::new(
            "flow sequence under an empty item",
            format!("tags:\n-\n  {}", sequence(deep)),
            Some(5),
        ),
        Depth::new(
            "item chain under a nested item",
            format!("tags:\n- - x\n  {items}x"),
            Some(5),
        ),
        Depth::new(
            "flow sequence under a key after a block scalar of an item",
            format!("tags:\n- k: |\n    x\n  l: {}", sequence(deep)),
            Some(6),
        ),
        Depth::new(
            "flow sequence as explicit value",
            format!("? k\n: {}", sequence(deep)),
            Some(4),
        ),
        Depth::new(
            "item chain as explicit value",
            format!("? k\n: {items}x"),
            Some(4),
        ),
        Depth::new(
            "flow sequence under a key holding a colon",
            format!("a:b: {}", sequence(deep)),
            Some(3),
        ),
        Depth::new(
            "flow mapping opened on each line under a key holding a colon",
            format!("a:b:\n{}", on_each_line("  ", deep)),
            Some(3 + deep),
        ),
        Depth::new(
            "flow sequence under a double-quoted key",
            format!("\"a\\\"b\": {}", sequence(deep)),
            Some(3),
        ),
        Depth::new(
            "flow sequence under a single-quoted key",
            format!("'a''b': {}", sequence(deep)),
            Some(3),
        ),
        Depth::new(
            "flow sequence under a flow key",
            format!("{{a: b}}:\n  {}", sequence(deep)),
            Some(4),
        ),
        Depth::new(
            "flow mapping opened on each line under a flow key",
            format!("{{a: b}}:\n{}", on_each_line("  ", deep)),
            Some(3 + deep),
        ),
        Depth::new(
            "flow sequence under a flow key holding a quoted bracket",
            format!("{{\"a}}\": b}}: {}", sequence(deep)),
            Some(3),
        ),
        Depth::new(
            "flow mapping continued past the bound after a plain value",
            format!("desc:\n  {{a: x,\n    b: {}}}", sequence(bound)),
            Some(5),
        ),
        Depth::new(
            "flow mapping continued past the bound after a bracket",
            format!(
                "desc:\n  {{a: [\n    {}x{}}}",
                "[".repeat(bound - 1),
                "]".repeat(bound)
            ),
            Some(5),
        ),
        Depth::new(
            "mapping nested by indentation",
            indented(deep + 1),
            Some(3 + deep),
        ),
        Depth::new(
            "flow sequence after a quoted continuation closes",
            format!("desc: \"a\nb\"\ntags: {}", sequence(deep)),
            Some(5),
        ),
        // Past the 1,000 levels at which a later libyaml stops.
        Depth::new(
            "flow sequence past a later libyaml's cap",
            format!("desc: {}", sequence(past_cap)),
            Some(3),
        ),
        Depth::new(
            "flow sequence past the cap after a tab before a comment",
            format!("desc: b\t#c\ntags: {}", sequence(past_cap)),
            Some(4),
        ),
        Depth::new(
            "flow sequence past the cap after a tab in a flow sequence",
            format!("desc: [x,\ty]\ntags: {}", sequence(past_cap)),
            Some(4),
        ),
        // U+0085 and a carriage return with its line feed break a line, and
        // a no-break space separates nothing.
        Depth::new(
            "flow sequence under a key holding a no-break space and hash",
            format!("a\u{a0}#b: {}", sequence(deep)),
            Some(3),
        ),
        Depth::new(
            "item chain after a next-line break",
            format!("tags:\n-\u{85}{items}x"),
            Some(4),
        ),
        Depth::new(
            "flow mapping opened on each CRLF line",
            format!(
                "desc:\r\n{}  x{}",
                "  {a:\r\n".repeat(deep),
                "}".repeat(deep)
            ),
            Some(3 + deep),
        ),
        Depth::new(
            "flow sequence under a flow key holding a no-break space and hash",
            format!("{{a: b\u{a0}#c}}: {}", sequence(deep)),
            Some(3),
        ),
        // Nesting exactly at the bound.
        Depth::new("at the bound", format!("tags: {}", sequence(bound)), None),
        Depth::new(
            "at the bound with another collection",
            format!("tags: {}\nmore: [x]", sequence(bound)),
            None,
        ),
        Depth::new(
            "flow sequence left open at the bound",
            format!(
                "desc:\n  {}\n  x{}\nmore: [x]",
                "[".repeat(bound),
                "]".repeat(bound)
            ),
            None,
        ),
        Depth::new(
            "flow mapping opening its line at the bound",
            format!("desc:\n  {}\nmore: [x]", mapping(bound)),
            None,
        ),
        Depth::new(
            "flow mapping opened on each line at the bound",
            format!("desc:\n{}\nmore: [x]", on_each_line("  ", bound)),
            None,
        ),
        Depth::new(
            "item chain at the bound",
            format!("tags:\n{}x\nmore: [x]", "- ".repeat(bound)),
            None,
        ),
        Depth::new(
            "item chain as explicit value at the bound",
            format!("? k\n: {}x\nmore: [x]", "- ".repeat(bound)),
            None,
        ),
        Depth::new(
            "at the bound under a later key of an item",
            format!("tags:\n- k: v\n  l: {}", sequence(bound - 2)),
            None,
        ),
        Depth::new(
            "mapping nested by indentation at the bound",
            indented(deep),
            None,
        ),
        Depth::new(
            "item chain split by a line separator",
            format!(
                "tags:\n{}\u{2028}{}x",
                "- ".repeat(bound),
                "- ".repeat(bound)
            ),
            None,
        ),
        Depth::new(
            "at the bound after a flow key holding a no-break space and hash",
            format!("tags:\n  {{a: b\u{a0}#c}}: x\nmore: {}", sequence(bound)),
            None,
        ),
        Depth::new(
            "at the bound after a flow sequence holding a no-break space and quote",
            format!("desc: [\u{a0}\"a]\nmore: \"x\"\nlast: {}", sequence(bound)),
            None,
        ),
        // Brackets and dashes held as text: block scalars, continued values,
        // quotes, comments and no-break spaces.
        Depth::new(
            "brackets in plain value",
            format!("desc: a {brackets}"),
            None,
        ),
        Depth::new(
            "brackets in block body",
            format!("desc: |\n{}", block_body("  ")),
            None,
        ),
        Depth::new("chain in block body", format!("desc: |\n  {items}x"), None),
        Depth::new(
            "brackets in continuation",
            format!("desc: plain\n  {brackets}"),
            None,
        ),
        Depth::new(
            "brackets in block body of an item",
            format!("tags:\n- k: |\n{}\n  l: x", block_body("    ")),
            None,
        ),
        Depth::new(
            "brackets in block body under a flow key",
            format!("tags:\n  [k]: |\n{}", block_body("    ")),
            None,
        ),
        Depth::new(
            "brackets in continuation of an anchored key",
            format!("tags:\n- &a k: plain\n   {brackets}"),
            None,
        ),
        Depth::new(
            "brackets in quoted continuation",
            format!("desc: \"a\n  {brackets}\""),
            None,
        ),
        Depth::new(
            "brackets in quoted continuation at the key column of an item",
            format!("tags:\n- k: \"a\n  {brackets} b\""),
            None,
        ),
        Depth::new(
            "brackets in single-quoted continuation at the key column of an item",
            format!("tags:\n- k: 'a\n  {brackets} b'"),
            None,
        ),
        Depth::new(
            "item chain in quoted continuation at the key column of an item",
            format!("tags:\n- k: \"a\n  {items}b\""),
            None,
        ),
        Depth::new(
            "brackets in quoted continuation at the column of a nested item",
            format!("tags:\n- - \"a\n  {brackets} b\""),
            None,
        ),
        Depth::new(
            "brackets in quoted continuation at column 0",
            format!("desc: \"a\n{brackets} b\""),
            None,
        ),
        Depth::new(
            "brackets after a doubled quote in single-quoted continuation",
            format!("desc: 'a\n''\n{brackets}'"),
            None,
        ),
        Depth::new(
            "brackets after an escaped quote in quoted continuation",
            format!("desc: \"a\n\\\"\n{brackets}\""),
            None,
        ),
        Depth::new(
            "brackets in quote left open in a flow mapping",
            format!("desc: {{\"x}}: {brackets}\n  \"}}"),
            None,
        ),
        Depth::new(
            "brackets in comment",
            format!("tags: # see: {brackets}"),
            None,
        ),
        Depth::new(
            "brackets in comment in a flow mapping",
            format!("desc: {{a: b # }}: {brackets}\n  }}"),
            None,
        ),
        Depth::new(
            "brackets after a colon and no-break space in plain value",
            format!("desc: a:\u{a0}{brackets}"),
            None,
        ),
        Depth::new(
            "brackets after a colon and ideographic space in plain value",
            format!("desc: a:\u{3000}{brackets}"),
            None,
        ),
        Depth::new(
            "brackets after a dash and no-break space in plain value",
            format!("desc: -\u{a0}{brackets}"),
            None,
        ),
        Depth::new(
            "item chain in plain value after a dash and no-break space",
            format!("tags:\n- -\u{a0}{items}x"),
            None,
        ),
        Depth::new(
            "brackets in plain value led by a no-break space",
            format!("tags:\n-\n \u{a0}{brackets}x"),
            None,
        ),
    ];
    let wrong: Vec<&str> = rows
        .iter()
        .filter(|row| {
            let refusal = row.line.map(|line| BlockIssue {
                line,
                reason: "collections nested deeper than 100 levels".to_owned(),
                cause: IssueCause::Parse,
            });
            let block = Block::compose(&format!("---\nname: page\n{}\n---", row.body));
            block.issues != Vec::from_iter(refusal)
        })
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

/// Checks that a flow mapping that is the root, opened on each line behind a
/// key the line grammar reads, `{a: ` on a line of its own, is read to the
/// bound and refused on the line of the mapping past it.
#[test]
fn flow_mapping_opened_behind_a_key_on_each_line_is_refused_past_the_bound() {
    let nest = |depth: usize| format!("---\n{}x{}\n---", "{a: \n".repeat(depth), "}".repeat(depth));
    // The root mapping is level 0, so one mapping more than the bound nests
    // to it, and one more again nests past it.
    let at_bound = Block::compose(&nest(MAX_NESTING + 1));
    assert!(at_bound.issues.is_empty(), "{:?}", at_bound.issues);
    let block = Block::compose(&nest(MAX_NESTING + 2));
    assert_eq!(block.kind, BlockKind::Invalid);
    let [issue] = block.issues.as_slice() else {
        panic!(
            "nesting past the bound should give one finding: {:?}",
            block.issues
        );
    };
    // The root mapping is level 0 on the line below the fence, so the
    // mapping at level 101 opens 101 lines below it.
    assert_eq!(issue.line, 2 + MAX_NESTING + 1);
    assert_eq!(issue.reason, "collections nested deeper than 100 levels");
}

/// A block behind a tag directive whose prefix is no UTF-8, with the line
/// and the reason of the one finding v1 raises on it, or `None` where v1
/// reads it.
struct Directive {
    name: &'static str,
    text: String,
    finding: Option<(usize, &'static str)>,
}

impl Directive {
    fn new(name: &'static str, text: String, finding: Option<(usize, &'static str)>) -> Self {
        Self {
            name,
            text,
            finding,
        }
    }
}

/// Checks that a tag directive whose prefix is no UTF-8 hides no nesting from
/// the bound, on both sides of it, with v1's answers. v1's loader fails to
/// make the event that opens such a document, its parser already past it,
/// and its composer never decodes a directive: so the count goes on, behind
/// the stream's start and behind a document's end alike, and the block is
/// read at the bound and refused on the line of the collection past it. A
/// tag that is no UTF-8 on a node behind the directive still ends the count,
/// the root's through the directive's own handle among them, and leaves the
/// block to the composer, which reports the tag.
#[test]
fn block_behind_a_tag_directive_that_does_not_decode_is_held_to_the_bound() {
    let refused = "collections nested deeper than 100 levels";
    let undecoded = "invalid start byte";
    let bound = MAX_NESTING;
    let deep = bound + 1;
    let nest = |depth: usize| format!("{}x{}", "[".repeat(depth), "]".repeat(depth));
    let overlong = "---\n%TAG !e! tag:%C0%80\n---";
    let surrogate = "---\n%TAG !e! tag:%ED%A0%80\n---";
    let second = "---\na: 1\n...\n%TAG !e! tag:%C0%80\n---";
    let rows = [
        Directive::new(
            "overlong at the bound",
            format!("{overlong} {{k: {}}}\n---", nest(bound)),
            None,
        ),
        Directive::new(
            "overlong past the bound",
            format!("{overlong} {{k: {}}}\n---", nest(deep)),
            Some((3, refused)),
        ),
        Directive::new(
            "surrogate past the bound",
            format!("{surrogate} {{k: {}}}\n---", nest(deep)),
            Some((3, refused)),
        ),
        Directive::new(
            "overlong far past the bound",
            format!("{overlong} {{k: {}}}\n---", nest(30_000)),
            Some((3, refused)),
        ),
        Directive::new(
            "behind a document's end, past the bound",
            format!("{second} {{k: {}}}\n---", nest(deep)),
            Some((5, refused)),
        ),
        Directive::new(
            "a root with a tag that decodes, past the bound",
            format!("{overlong} !!map {{k: {}}}\n---", nest(deep)),
            Some((3, refused)),
        ),
        Directive::new(
            "a root tagged through the directive",
            format!("{overlong} !e!x {{k: {}}}\n---", nest(deep + 1)),
            Some((1, undecoded)),
        ),
        Directive::new(
            "a verbatim tag on the nest",
            format!("{overlong} {{k: !<%C0%80> {}}}\n---", nest(deep)),
            Some((1, undecoded)),
        ),
    ];
    let wrong: Vec<&str> = rows
        .iter()
        .filter(|row| {
            let expected = row.finding.map(|(line, reason)| BlockIssue {
                line,
                reason: reason.to_owned(),
                cause: IssueCause::Parse,
            });
            Block::compose(&row.text).issues != Vec::from_iter(expected)
        })
        .map(|row| row.name)
        .collect();
    assert_eq!(wrong, Vec::<&str>::new());
}

/// Checks that a tag that is no UTF-8 ends the count before the collection
/// it is on is counted, as the loader fails to make that collection's event
/// before v1 counts it: on the collection past the bound, the block is left
/// to the composer, which reports the tag; on a scalar one level deeper, the
/// collection past the bound is counted first and refused.
#[test]
fn tag_that_does_not_decode_ends_the_count_before_its_collection() {
    let tag = "!<%C0%80>";
    let closed = "]".repeat(MAX_NESTING + 1);
    let on_collection = format!("---\nk: {}{tag} [x{closed}\n---", "[".repeat(MAX_NESTING));
    let block = Block::compose(&on_collection);
    assert_eq!(block.kind, BlockKind::Invalid);
    let reasons: Vec<&str> = block
        .issues
        .iter()
        .map(|issue| issue.reason.as_str())
        .collect();
    assert_eq!(reasons, ["invalid start byte"]);
    let on_scalar = format!(
        "---\nk: {}{tag} x{closed}\n---",
        "[".repeat(MAX_NESTING + 1)
    );
    let block = Block::compose(&on_scalar);
    let reasons: Vec<&str> = block
        .issues
        .iter()
        .map(|issue| issue.reason.as_str())
        .collect();
    assert_eq!(reasons, ["collections nested deeper than 100 levels"]);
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
