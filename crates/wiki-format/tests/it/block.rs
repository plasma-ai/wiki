//! Composition of a YAML mapping and the findings it gives the page reader.

use test_case::test_case;
use wiki_format::Block;
use wiki_format::BlockIssue;
use wiki_format::BlockKind;
use wiki_format::FieldValue;
use wiki_format::Frontmatter;
use wiki_format::IssueCause;
use wiki_format::Scalar;
use wiki_format::ScalarStyle;

use crate::support::TestResult;

/// Checks that the first value wins and duplicate findings follow file lines, even through aliases.
#[test]
fn repeated_keys_report_their_source_lines_once() -> TestResult {
    let page = Frontmatter::new(concat!(
        "---\n",
        "\u{feff}\u{feff}name: café\n",
        "intro: \"中\u{85}x\u{2028}y\u{2029}z\"\n",
        "author: &by\n",
        "  id: first\n",
        "  id: second\n",
        "copy: *by\n",
        "'name': last\n",
        "---",
    ));
    assert_eq!(page.name()?.as_deref(), Some("café"));
    assert_eq!(page.field_line("name"), Some(2));
    assert_eq!(
        page.field_text("name"),
        Some("\u{feff}\u{feff}name: café\n")
    );
    assert_eq!(
        page.issues(),
        [
            BlockIssue {
                line: 6,
                cause: IssueCause::DuplicateKey,
                reason: "duplicate key 'id' in a nested mapping".to_owned(),
            },
            BlockIssue {
                line: 8,
                cause: IssueCause::DuplicateKey,
                reason: "duplicate key 'name' (first at line 2)".to_owned(),
            },
        ]
    );
    Ok(())
}

/// Checks that values keep their text, style and tag even when the tag would construct another type.
#[test]
fn composition_resolves_tags_without_converting_values() {
    let block =
        Block::compose("count: 012\ncode: !!str 012\nflag: ! 'yes'\nlabel: 'yes'\ntags: []");
    assert_eq!(block.kind, BlockKind::Mapping);
    for (key, value, style, tag) in [
        ("count", "012", ScalarStyle::Plain, "int"),
        ("code", "012", ScalarStyle::Plain, "str"),
        ("flag", "yes", ScalarStyle::SingleQuoted, "bool"),
        ("label", "yes", ScalarStyle::SingleQuoted, "str"),
    ] {
        assert_eq!(
            block.field(key),
            Some(&FieldValue::Scalar(Scalar {
                text: value.to_owned(),
                style,
                tag: format!("tag:yaml.org,2002:{tag}"),
            })),
            "{key}"
        );
    }
    assert_eq!(block.field("tags"), Some(&FieldValue::Collection));
    assert_eq!(block.field("absent"), None);
}

/// Checks that a recursive alias terminates and preserves fields after the cycle.
#[test]
fn a_recursive_collection_keeps_its_following_field() -> TestResult {
    let page = Frontmatter::new("---\ntags: &tags [*tags]\ndesc: Still here.\n---");
    assert!(page.issues().is_empty(), "{:?}", page.issues());
    assert!(page.is_collection_field("tags"));
    assert_eq!(page.desc()?.as_deref(), Some("Still here."));
    Ok(())
}

/// Checks that a bad key or value points to its source, even when parsing fails on a later line.
#[test_case("name: *missing", 2, IssueCause::Parse, "found undefined alias"; "missing anchor")]
#[test_case(
    "a: &x 1\nb: &x 2", 3, IssueCause::Parse,
    "found duplicate anchor (first at line 2)";
    "reused anchor"
)]
#[test_case(
    "name: a\n---\nname: b", 3, IssueCause::Parse,
    "expected a single document in the stream, but found another document";
    "two documents"
)]
#[test_case(
    "desc: a\n  b: c", 3, IssueCause::Parse,
    "mapping values are not allowed in this context";
    "colon in a continuation"
)]
#[test_case(
    "# note\nslip\n  b: c", 3, IssueCause::Parse,
    "mapping values are not allowed in this context";
    "missing key"
)]
#[test_case(
    "name: n\ndesc: \"\\xg0\"", 3, IssueCause::Escape,
    "did not find expected hexadecimal number";
    "malformed escape"
)]
#[test_case("- name: a", 1, IssueCause::NonMapping, "frontmatter is not a mapping"; "list")]
#[test_case(
    "&root\na: 1\n*root : 2", 2, IssueCause::NonScalarKey,
    "a key is not a scalar";
    "root alias as a key"
)]
#[test_case(
    "a: &key name\n*key : b", 3, IssueCause::DuplicateKey,
    "key 'name' is an alias of the node at line 2";
    "alias as a key"
)]
fn a_finding_names_the_problem_and_the_file_line(
    body: &str,
    line: usize,
    cause: IssueCause,
    reason: &str,
) {
    let page = Frontmatter::new(format!("---\n{body}\n---"));
    assert_eq!(
        page.issues(),
        [BlockIssue {
            line,
            cause,
            reason: reason.to_owned()
        }]
    );
}

/// Checks the first collection past the bound, or a valid mapping if the bound is respected.
fn check_depth(body: &str, refused: Option<usize>) {
    let block = Block::compose(&format!("---\n{body}\n---"));
    if let Some(line) = refused {
        assert_eq!(
            block.issues,
            [BlockIssue {
                line,
                cause: IssueCause::Parse,
                reason: "collections nested deeper than 100 levels".to_owned(),
            }]
        );
        assert_eq!(block.kind, BlockKind::Invalid);
        assert!(block.fields.is_empty());
    } else {
        assert!(block.issues.is_empty(), "{:?}", block.issues);
        assert_eq!(block.kind, BlockKind::Mapping);
    }
}

/// Checks that the root is level zero and the limit counts open collections of every kind.
#[test_case("[", "]"; "flow sequence")]
#[test_case("{a: ", "}"; "flow mapping")]
#[test_case("- ", ""; "block sequence")]
#[test_case("? ", ""; "explicit keys")]
fn one_hundred_nested_collections_fit(open: &str, close: &str) {
    for (depth, line) in [(100, None), (101, Some(3))] {
        let value = format!("{}x{}", open.repeat(depth), close.repeat(depth));
        check_depth(&format!("field:\n  {value}\nmore: [y]"), line);
    }
}

/// Checks that indentation alone can take a mapping over the nesting limit.
#[test]
fn nested_mappings_need_no_brackets_to_reach_the_limit() {
    let mut body = String::new();
    for depth in 0..=100 {
        body.push_str(&" ".repeat(depth));
        body.push_str("key:\n");
    }
    check_depth(&body, None);
    body.push_str(&" ".repeat(101));
    body.push_str("key: leaf");
    check_depth(&body, Some(103));
}

/// Checks that depth follows the nesting under an item, including a later key after a literal.
#[test]
fn mixed_collections_identify_the_first_line_over_the_limit() {
    let body = |depth| {
        format!(
            "tags:\r\n- text: |\r\n    sample\r\n  more:\r\n{}    x{}",
            "    {a:\r\n".repeat(depth),
            "}".repeat(depth)
        )
    };
    // The sequence and the item's mapping use two levels before line 6.
    check_depth(&body(98), None);
    check_depth(&body(99), Some(104));
    let root = |depth| format!("{}x{}", "{a: \n".repeat(depth), "}".repeat(depth));
    check_depth(&root(101), None);
    check_depth(&root(102), Some(103));
}

/// Checks that scalar contents and comments cannot exhaust the nesting limit or hide real nesting.
#[test]
fn brackets_in_text_do_not_count_toward_the_limit() {
    let marks = "[".repeat(101);
    let body = format!(
        "desc: 'it''s\n{marks}'\ncode: |\n  {marks}\nplain: a:\u{a0}{marks}\nname: rock 'n roll # {marks}"
    );
    check_depth(&body, None);
    check_depth(
        &format!("{body}\ntags: {marks}x{}", "]".repeat(101)),
        Some(8),
    );
}

/// Checks that even a malformed tag directive leaves the nesting limit in force.
#[test_case("%C0%80"; "overlong encoding")]
#[test_case("%ED%A0%80"; "surrogate")]
fn an_unused_tag_prefix_cannot_hide_deep_nesting(prefix: &str) {
    let body = |depth| {
        format!(
            "%TAG !e! tag:{prefix}\n--- {{k: {}x{}}}",
            "[".repeat(depth),
            "]".repeat(depth)
        )
    };
    check_depth(&body(100), None);
    check_depth(&body(101), Some(3));
    check_depth(&format!("a: 1\n...\n{}", body(101)), Some(5));
}

/// Checks that an invalid node tag fails before its collection opens, but after any outer limit.
#[test]
fn node_tags_and_depth_errors_follow_source_order() {
    let nest = |depth| format!("{}x{}", "[".repeat(depth), "]".repeat(depth));
    let directive = "%TAG !e! tag:%C0%80\n---";
    for body in [
        format!("{directive} !e!map {{k: {}}}", nest(102)),
        format!("{directive} {{k: !<%C0%80> {}}}", nest(101)),
        format!("k: {}!<%C0%80> [x{}", "[".repeat(100), "]".repeat(101)),
    ] {
        let block = Block::compose(&format!("---\n{body}\n---"));
        assert_eq!(
            block.issues,
            [BlockIssue {
                line: 1,
                cause: IssueCause::Parse,
                reason: "invalid start byte".to_owned(),
            }],
            "{body:?}"
        );
    }
    check_depth(
        &format!("k: {}!<%C0%80> x{}", "[".repeat(101), "]".repeat(101)),
        Some(2),
    );
}

/// Checks that the depth guard stops a very deep document before composition.
#[test]
fn extreme_depth_behind_a_bad_tag_prefix_is_rejected() {
    let nested = format!("{}x{}", "[".repeat(30_000), "]".repeat(30_000));
    check_depth(
        &format!("%TAG !e! tag:%C0%80\n--- {{k: {nested}}}"),
        Some(3),
    );
}
