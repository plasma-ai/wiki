//! Editable field boundaries, including difficult inputs to the line grammar.

use std::collections::BTreeSet;
use std::time::Duration;
use std::time::Instant;

use test_case::test_case;
use wiki_format::Frontmatter;
use wiki_format::repair_breaks_frontmatter;

use crate::support::TestResult;

/// Checks that a writer sees whole fields even across a column-zero continuation and document end.
#[test]
fn composed_spans_keep_quotes_items_and_the_document_tail_separate() {
    let text = "---\nname: 茶\n'desc': \"first\nname: last\"\ntags:\n- 茶\n... # end\n# note\n---";
    let page = Frontmatter::new(text);
    let lines = text.split('\n').collect::<Vec<_>>();
    assert_eq!(page.field_span("desc"), Some(14..41));
    assert_eq!(
        page.field_text("desc"),
        Some("'desc': \"first\nname: last\"\n")
    );
    assert_eq!(
        page.field_line_ranges(&lines, &["desc"]),
        BTreeSet::from([3, 4])
    );
    assert_eq!(page.field_text("tags"), Some("tags:\n- 茶\n"));
    assert_eq!(page.field_line("tags"), Some(5));
    assert_eq!(&text[page.block_end()..], "... # end\n# note\n---");
}

/// Checks that a sequence belongs to a damaged field only when its key line has no value.
#[test_case("", "tags:\n- tea\n  # note\n"; "bare key")]
#[test_case(" &t # list", "tags: &t # list\n- tea\n  # note\n"; "properties and comment")]
#[test_case(" coffee", "tags: coffee\n"; "scalar value")]
fn fallback_limits_a_field_to_its_own_items(value: &str, expected: &str) {
    let page = Frontmatter::new(format!(
        "---\ntags:{value}\n- tea\n  # note\nname: [a,\n---"
    ));
    assert_eq!(page.field_text("tags"), Some(expected));
}

/// Checks that a damaged collection does not claim a custom field or the text after it.
#[test]
fn a_column_zero_item_can_contain_a_url() {
    let text = "---\nsources:\n- https://example.com\n  # note\nother key: [\n  next\n---";
    let page = Frontmatter::new(text);
    let lines = text.split('\n').collect::<Vec<_>>();
    assert_eq!(
        page.field_line_ranges(&lines, &["sources"]),
        BTreeSet::from([2, 3, 4])
    );
    assert_eq!(
        page.field_line_ranges(&lines[..3], &["sources"]),
        BTreeSet::from([2, 3])
    );
}

/// Checks that a long run of properties or a single long tag cannot exhaust the reader's stack.
#[test]
fn a_megabyte_line_before_a_key_does_not_hide_it() -> TestResult {
    let properties = "&x ".repeat(500_000);
    let token = format!("!{}", "x".repeat(1_000_000));
    let repaired = Frontmatter::new("---\nname: N\ndesc: D.\ncreated: C\nupdated: U\n---");
    for (text, line, lost_key) in [
        (
            format!("---\n<<: {{}}\nk: \"\n{properties}a\"\nname: \"v\"\n---"),
            5,
            false,
        ),
        (format!("---\nk: [\n{properties}a\nname: v\n---"), 4, true),
        (format!("---\nk: [\n{token}\nname: v\n---"), 4, true),
        (format!("---\nk: [\n{properties}name: v\n---"), 3, true),
    ] {
        let page = Frontmatter::new(text);
        assert_eq!(page.field_line("name"), Some(line));
        assert_eq!(repair_breaks_frontmatter(&page, &repaired)?, lost_key);
    }
    Ok(())
}

/// Checks that finding a lost final field stays practical on a large, malformed mapping.
#[test]
fn a_hundred_thousand_fields_can_be_checked_for_loss() -> TestResult {
    let keys: String = (0..100_000).map(|key| format!("k{key}: v\n")).collect();
    let page = |name: &str, keys: &str| {
        Frontmatter::new(format!(
            "---\nname: {name}\ndesc: d.\n{keys}created: c\nupdated: u\n---"
        ))
    };
    let before = page("a: b", &keys);
    let kept = page("N", &keys);
    let lost = page("N", keys.strip_suffix("k99999: v\n").expect("last key"));
    // Time the loss check alone. Searching the entire mapping for each field takes nearly a minute.
    for block in [&before, &kept, &lost] {
        block.block();
    }
    let start = Instant::now();
    assert!(!repair_breaks_frontmatter(&before, &kept)?);
    assert!(repair_breaks_frontmatter(&before, &lost)?);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
    Ok(())
}
