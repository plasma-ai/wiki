//! Tests for the issues of `lint`: the kinds v1 has, the row `lint --json`
//! writes for an issue, with v1's answers, and the edges of the checks of
//! one file.
//!
//! What the checks of one file report is held to v1's by the probe's
//! `lint_file`, on every page and index of the corpora and on drawn files.
//! These tests pin the edges a draw rarely lands on.

use std::iter;

use test_case::test_case;
use wiki_core::RelativePath;
use wiki_core::lint;
use wiki_core::lint::CheckedFile;
use wiki_core::lint::FileKind;
use wiki_core::lint::Issue;
use wiki_core::lint::IssueKind;
use wiki_core::lint::IssueValue;
use wiki_core::notice::Notice;
use wiki_core::settings::TimestampPolicy;
use wiki_format::Frontmatter;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::time::Format;
use wiki_pytext::time::TzInfo;

use crate::support::TestResult;

/// The format of v1's default timestamp policy.
const FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";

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

/// Checks that a desc draws the long-desc note only past 500 code points,
/// whatever the bytes of each: one of 500 draws none and one of 501 draws
/// the note with its length.
#[test_case('a', 500, None; "500 ascii")]
#[test_case('a', 501, Some(501); "501 ascii")]
#[test_case('\u{e9}', 500, None; "500 two-byte")]
#[test_case('\u{e9}', 501, Some(501); "501 two-byte")]
#[test_case('\u{1f600}', 500, None; "500 four-byte")]
#[test_case('\u{1f600}', 501, Some(501); "501 four-byte")]
fn a_desc_draws_the_long_note_past_500_code_points(
    character: char,
    length: usize,
    noted: Option<usize>,
) -> TestResult {
    let desc: String = iter::repeat_n(character, length - 1).collect();
    let text = format!("---\nname: a\ndesc: {desc}.\n---\n");
    let path = RelativePath::new("a.md")?;
    let (block, _) = wiki_format::parse_page(&text);
    let file = checked(&path, &text, block.as_ref());
    let run = lint::lint_block(&file, false, &default_policy()?);
    assert_eq!(run.result?, []);
    let expected: Vec<Notice> = noted
        .map(|length| Notice::DescLong {
            path: "a.md".to_owned(),
            length,
        })
        .into_iter()
        .collect();
    assert_eq!(run.notices, expected);
    Ok(())
}

/// Checks that a block a strict reader rejects draws v1's `invalid_yaml`
/// issue, with the remedy for its cause: a block that is no mapping, a key
/// that is no scalar and a repeated key.
#[test_case(
    "---\n- a\n- b\n---\n",
    "a.md: Invalid YAML frontmatter (line 1): frontmatter is not a mapping; no strict reader \
     finds key: value pairs in it";
    "no mapping"
)]
#[test_case(
    "---\nname: a\ndesc: A.\n[x]: 1\n---\n",
    "a.md: Invalid YAML frontmatter (line 4): a key is not a scalar; the wiki reads the block \
     by its line grammar alone";
    "no scalar key"
)]
#[test_case(
    "---\nname: a\ndesc: A.\nname: b\n---\n",
    "a.md: Invalid YAML frontmatter (line 4): duplicate key 'name' (first at line 2); a strict \
     reader rejects the block or keeps the last copy, the wiki reads the first";
    "repeated key"
)]
fn a_rejected_block_draws_the_remedy_for_its_cause(text: &str, expected: &str) -> TestResult {
    let path = RelativePath::new("a.md")?;
    let (block, _) = wiki_format::parse_page(text);
    let file = checked(&path, text, block.as_ref());
    let run = lint::lint_block(&file, false, &default_policy()?);
    let texts: Vec<String> = run
        .result?
        .iter()
        .filter(|issue| issue.kind() == IssueKind::InvalidYaml)
        .map(|issue| issue.text().to_owned())
        .collect();
    assert_eq!(texts, [expected]);
    Ok(())
}

/// Checks that a directive on the last line is read: a start left open
/// there is dangling, with or without a newline after it, and an end there
/// closes the region above it, whose lines it holds.
#[test_case("# T\n\n<!-- start: no-lint -->", &[], Some(3); "start, no newline")]
#[test_case("# T\n\n<!-- start: no-lint -->\n", &[], Some(3); "start, newline")]
#[test_case("# T\n<!-- start: no-lint -->\nx\n<!-- end: no-lint -->", &[2, 3, 4], None; "end")]
fn a_directive_on_the_last_line_is_read(
    text: &str,
    suppressed: &[usize],
    dangling: Option<usize>,
) -> TestResult {
    let path = RelativePath::new("a.md")?;
    let masked = wiki_format::mask_code(text);
    let (lines, issues) = lint::lint_regions(&path, &masked);
    assert_eq!(lines.into_iter().collect::<Vec<_>>(), suppressed);
    let texts: Vec<String> = issues.iter().map(|issue| issue.text().to_owned()).collect();
    let expected: Vec<String> = dangling
        .map(|line| format!("a.md: Dangling '<!-- start: no-lint -->' (line {line})"))
        .into_iter()
        .collect();
    assert_eq!(texts, expected);
    Ok(())
}

/// Returns v1's default timestamp policy.
fn default_policy() -> TestResult<TimestampPolicy> {
    Ok(TimestampPolicy {
        format: Format::new(FORMAT)?,
        format_text: FORMAT.to_owned(),
        zone: TzInfo::UTC,
        zone_key: None,
    })
}

/// Returns the page `path` whose text is `text` and whose block is
/// `block`, as the plan hands it on with nothing to rewrite.
fn checked<'a>(
    path: &'a RelativePath,
    text: &'a str,
    block: Option<&'a Frontmatter>,
) -> CheckedFile<'a> {
    CheckedFile {
        kind: FileKind::Page,
        path,
        text,
        crlf: false,
        block,
        planned: text,
        refusal: None,
    }
}
