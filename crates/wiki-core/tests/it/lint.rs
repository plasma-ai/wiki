//! Tests for the issues of `lint`: the kinds v1 has, and the row
//! `lint --json` writes for an issue, with v1's answers.

use wiki_core::lint::Issue;
use wiki_core::lint::IssueKind;
use wiki_core::lint::IssueValue;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;

/// The kind list of the harness, which names every issue kind of v1.
const KINDS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../parity/kinds.toml"
));

/// Returns the names of the `[issues]` table of the kind list, in its
/// order.
fn listed_kinds() -> Vec<&'static str> {
    let table = KINDS
        .split_once("[issues]\n")
        .map_or("", |(_, table)| table);
    let table = table.split_once("\n[").map_or(table, |(table, _)| table);
    table
        .split('\n')
        .filter_map(|line| line.split_once(" = ").map(|(name, _)| name))
        .collect()
}

/// Checks that the kinds are the issue kinds the kind list holds, each
/// under its name there.
#[test]
fn the_kinds_are_the_kinds_of_v1() {
    let names: Vec<_> = IssueKind::ALL.into_iter().map(IssueKind::name).collect();
    assert_eq!(names, listed_kinds());
}

/// Checks that an issue writes v1's row: the severity, the kind, the path,
/// each field in the order it was given, and the line last, a number as a
/// number and a list as a list.
#[test]
fn an_issue_writes_the_row_v1_writes() {
    let options = DumpOptions {
        ensure_ascii: false,
        ..DumpOptions::default()
    };
    let bare = Issue::new(IssueKind::MissingIndex, "a", "a/: Missing index");
    assert_eq!(
        json::dumps(&bare.row(), options),
        r#"{"severity": "issue", "kind": "missing_index", "path": "a", "text": "a/: Missing index"}"#
    );

    let numbered = Issue::new(
        IssueKind::InvalidYaml,
        "a.md",
        "a.md: Invalid YAML frontmatter (line 3): mapping values are not allowed here; quote the value",
    )
    .with("line", 3)
    .with("reason", "mapping values are not allowed here");
    assert_eq!(
        json::dumps(&numbered.row(), options),
        r#"{"severity": "issue", "kind": "invalid_yaml", "path": "a.md", "line": 3, "reason": "mapping values are not allowed here", "text": "a.md: Invalid YAML frontmatter (line 3): mapping values are not allowed here; quote the value"}"#
    );

    let listed = Issue::new(
        IssueKind::ControlCharacter,
        "a.md",
        "a.md: Control character in desc (line 4): U+0009 (\\t), U+000C (\\f); fix",
    )
    .with("field", "desc".to_owned())
    .with("line", 4)
    .with("characters", vec!["U+0009".to_owned(), "U+000C".to_owned()]);
    assert_eq!(
        json::dumps(&listed.row(), options),
        r#"{"severity": "issue", "kind": "control_character", "path": "a.md", "field": "desc", "line": 4, "characters": ["U+0009", "U+000C"], "text": "a.md: Control character in desc (line 4): U+0009 (\\t), U+000C (\\f); fix"}"#
    );
}

/// Checks that an issue gives back its kind, its path, its fields in order
/// and its line.
#[test]
fn an_issue_gives_back_what_it_was_made_of() {
    let issue = Issue::new(
        IssueKind::BrokenLink,
        "_index.md",
        "_index.md: Broken link [[a|A]]",
    )
    .with("target", "a")
    .with("label", "A");
    assert_eq!(issue.kind(), IssueKind::BrokenLink);
    assert_eq!(issue.path(), "_index.md");
    assert_eq!(
        issue.fields(),
        [
            ("target", IssueValue::Text("a".to_owned())),
            ("label", IssueValue::Text("A".to_owned())),
        ]
    );
    assert_eq!(issue.text(), "_index.md: Broken link [[a|A]]");
}
