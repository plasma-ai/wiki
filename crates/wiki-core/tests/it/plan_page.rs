//! Tests for the text and notices proposed for one page.

use test_case::test_case;
use wiki_core::RelativePath;
use wiki_core::notice::Notice;
use wiki_core::plan::plan_page;

use crate::support::TestResult;

/// The time used to fill missing stamps.
const NOW: &str = "2026-01-02T03:04:05Z";

/// Checks that adoption seeds a title only from an authored heading outside code.
#[test_case("\u{feff}\u{feff}# null\n\nBody.", Some("null"), "title: 'null'\n", "# null\n\nBody." ; "literal null behind byte order marks")]
#[test_case("#  \n\nBody.", None, "", "# notes/start\n\nBody." ; "blank heading")]
#[test_case("```\n# example\n```\n", None, "", "# notes/start\n\n```\n# example\n```\n" ; "only heading in code")]
fn bare_pages_gain_a_block_and_a_heading(
    input: &str,
    title: Option<&str>,
    field: &str,
    body: &str,
) -> TestResult {
    let path = RelativePath::new("notes/start.md")?;
    let page = plan_page(&path, "notes/start", input, NOW, false)?;
    assert_eq!(
        page.text,
        format!(
            "---\nname: notes/start\n{field}desc: ...\ntags: []\nsources: []\ncreated: {NOW}\nupdated: {NOW}\n---\n\n{body}"
        )
    );
    assert_eq!(
        page.notices,
        [Notice::PageAdopt {
            path: "notes/start.md".to_owned(),
            title: title.map(str::to_owned),
        }]
    );
    let again = plan_page(
        &path,
        "notes/start",
        &page.text,
        "2026-02-01T00:00:00Z",
        false,
    )?;
    assert_eq!(again.text, page.text);
    assert!(again.notices.is_empty());
    Ok(())
}

/// Checks that required titles preserve an author's choice and leave an absent H1 absent.
#[test_case("title: Mine", "# Old", "title: Mine", "# Mine" ; "authored")]
#[test_case("title:", "# Old", "title: null", "# start" ; "blank")]
#[test_case("title: null", "Body.", "title: null", "Body." ; "placeholder and no heading")]
fn required_titles_control_existing_headings(
    field: &str,
    body: &str,
    title: &str,
    expected: &str,
) -> TestResult {
    let path = RelativePath::new("start.md")?;
    let text = format!("---\nname: old\n{field}\ncategory: null\n---\n\n{body}");
    let page = plan_page(&path, "start", &text, NOW, true)?;
    assert_eq!(
        page.text,
        format!(
            "---\nname: start\n{title}\ndesc: ...\ncreated: {NOW}\nupdated: {NOW}\n---\n\n{expected}"
        )
    );
    assert!(page.notices.is_empty());
    Ok(())
}

/// Checks that an unsafe repair preserves the whole page and explains the refusal.
#[test_case("\u{feff}---\nname: draft", "no closing ---" ; "open block")]
#[test_case("---\n- draft\n---", "not a key: value mapping" ; "sequence")]
#[test_case("---\n{name: draft}\n---", "keys are not column-0 key: value lines" ; "flow mapping")]
#[test_case("---\ntags: [a,\ndesc: d\nk: v]\n---", "its repair would break the YAML" ; "key inside a collection")]
fn unsafe_frontmatter_keeps_the_original_heading(block: &str, reason: &str) -> TestResult {
    let path = RelativePath::new("start.md")?;
    let text = format!("{block}\n\n# Draft\n\nKeep me.");
    let page = plan_page(&path, "start", &text, NOW, true)?;
    assert_eq!(page.text, text);
    assert_eq!(
        page.notices,
        [Notice::FrontmatterMalformed {
            path: "start.md".to_owned(),
            reason: reason.to_owned(),
        }]
    );
    Ok(())
}
