//! The details a notice preserves for scripts and quotes for the terminal.

use std::collections::BTreeMap;

use test_case::test_case;
use wiki_core::notice::Level;
use wiki_core::notice::Notice;
use wiki_pytext::json;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;

use crate::support::TestResult;

/// Reads a report row by field name.
fn row(notice: &Notice) -> BTreeMap<String, Value> {
    let Value::Dict(fields) = notice.row() else {
        panic!("expected an object for {notice:?}");
    };
    fields.into_iter().collect()
}

/// Checks that a diagnostic quotes each unsafe link component and JSON keeps the original names.
#[test]
fn stale_link_suggestions_are_safe_on_one_line() -> TestResult {
    let notice = Notice::LinkStale {
        path: "a\nb.md".to_owned(),
        target: "x\u{1b}".to_owned(),
        canonical: Some("notes/\u{202e}x".to_owned()),
    };
    assert_eq!(notice.level(), Level::Info);
    assert_eq!(
        notice.diagnostic(),
        r"'a\nb.md': Stale link [['x\x1b']] (use [['notes/\u202ex']])"
    );
    let expected = json::strict_loads(
        r#"{
            "severity": "note", "kind": "link_stale", "path": "a\nb.md",
            "target": "x\u001b", "canonical": "notes/\u202ex",
            "text": "a\nb.md: Stale link [[x\u001b]] (use [[notes/\u202ex]])"
        }"#,
    )?;
    assert_eq!(notice.row(), expected);
    Ok(())
}

/// Checks that resolver notes carry the unquoted text once, with no extra diagnostic field.
#[test]
fn resolution_has_separate_text_for_scripts_and_the_terminal() -> TestResult {
    let notice = Notice::ResolverNotice {
        text: "/w/a\nb: inside the wiki at /w; using that root".to_owned(),
        diagnostic: r"'/w/a\nb': inside the wiki at /w; using that root".to_owned(),
    };
    assert_eq!(notice.level(), Level::Warning);
    assert_eq!(
        notice.diagnostic(),
        r"'/w/a\nb': inside the wiki at /w; using that root"
    );
    let expected = json::strict_loads(
        r#"{
            "severity": "note", "kind": "resolver_notice",
            "text": "/w/a\nb: inside the wiki at /w; using that root"
        }"#,
    )?;
    assert_eq!(notice.row(), expected);
    Ok(())
}

/// Checks that Git's undecodable bytes and literal escape sequences are distinguishable in prose.
#[test_case(b"draft-\x80", r"'draft-\udc80'"; "undecodable byte")]
#[test_case(br"draft-\udc80", r"'draft-\\udc80'"; "literal escape")]
fn git_patterns_are_quoted_from_the_original_bytes(pattern: &[u8], quoted: &str) {
    let notice = Notice::PathUntrackable {
        path: b"page-\xff.md".to_vec(),
        source: b"global\nrules".to_vec(),
        line: 7,
        pattern: pattern.to_vec(),
    };
    let diagnostic = notice.diagnostic();
    assert!(
        diagnostic.starts_with(r"'page-\udcff.md': indexed"),
        "{diagnostic}"
    );
    assert!(
        diagnostic.contains(&format!(r"('global\nrules':7 {quoted})")),
        "{diagnostic}"
    );
    let fields = row(&notice);
    assert_eq!(fields["path"], Value::Str(r"page-\udcff.md".to_owned()));
    assert_eq!(fields["source"], Value::Str("global\nrules".to_owned()));
    assert_eq!(fields["line"], Value::Int(Int::from(7_usize)));
    assert_eq!(fields["pattern"], Value::Str(r"draft-\udc80".to_owned()));
}

/// Checks that only an actual heading earns the title hint and only an absent field is omitted.
#[test_case(None, "frontmatter added"; "absent")]
#[test_case(Some(""), "frontmatter added"; "empty")]
#[test_case(Some("Tools"), "frontmatter added; title: seeded from its H1"; "seeded")]
fn adoption_distinguishes_an_absent_title_from_an_empty_one(title: Option<&str>, detail: &str) {
    let notice = Notice::PageAdopt {
        path: "tools.md".to_owned(),
        title: title.map(str::to_owned),
    };
    assert_eq!(
        notice.diagnostic(),
        format!("Adopted bare page: tools.md ({detail})")
    );
    assert_eq!(
        row(&notice).remove("title"),
        title.map(|text| Value::Str(text.to_owned()))
    );
}

/// Checks that an overwrite names the page to edit even when only its link target is known.
#[test_case(None, "tools.md"; "implicit page")]
#[test_case(Some(""), "tools.md"; "empty page")]
#[test_case(Some("tools/_index.md"), "tools/_index.md"; "explicit index")]
fn overwrite_warnings_direct_the_author_to_the_source(page: Option<&str>, source: &str) {
    let notice = Notice::DescOverwrite {
        path: "_index.md".to_owned(),
        target: "tools".to_owned(),
        label: "Tools".to_owned(),
        page: page.map(str::to_owned),
    };
    assert_eq!(notice.level(), Level::Warning);
    let line = notice.diagnostic();
    assert!(line.contains("[[tools|Tools]] in _index.md"), "{line}");
    assert!(line.ends_with(&format!("edit it in {source})")), "{line}");
    assert_eq!(
        row(&notice).remove("page"),
        page.map(|text| Value::Str(text.to_owned()))
    );
}

/// Checks that the first control character includes a total only when more follow.
#[test_case(1, ""; "one")]
#[test_case(3, ", the first of 3"; "several")]
fn control_character_counts_are_numeric(count: usize, suffix: &str) {
    let notice = Notice::ContentControlCharacter {
        path: "notes.md".to_owned(),
        line: 2,
        character: "U+0007".to_owned(),
        count,
    };
    let fields = row(&notice);
    assert_eq!(fields["line"], Value::Int(Int::from(2_usize)));
    assert_eq!(fields["count"], Value::Int(Int::from(count)));
    assert_eq!(
        notice.diagnostic(),
        format!("notes.md: Control character in content (line 2): U+0007{suffix}")
    );
}
