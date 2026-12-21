//! Page boundaries and word counts.

use proptest::prelude::*;
use test_case::test_case;
use wiki_format::parse_page;
use wiki_format::render_page;
use wiki_format::split_page;

/// Checks that only a first-line opener and a column-zero closer cut frontmatter from a page.
#[test_case("---\n---", Some(("---\n---", 2)), ""; "closing fence at EOF")]
#[test_case(
    "---\r\nname: café  \r\n---\r\n\r\nBody",
    Some(("---\r\nname: café  \r\n---\r", 3)),
    "\r\nBody"; "CRLF and trailing spaces"
)]
#[test_case(
    "\u{feff} --- \ndesc: |\n  ---\n---  \nBody\n",
    Some(("\u{feff} --- \ndesc: |\n  ---\n---  ", 4)),
    "Body\n"; "marked opener and an indented fence"
)]
#[test_case("\n---\n---", None, "\n---\n---"; "late opening fence")]
#[test_case("---\nword\n ---", None, "---\nword\n ---"; "unclosed block")]
fn a_page_keeps_the_exact_text_on_each_side_of_its_fence(
    text: &str,
    block: Option<(&str, usize)>,
    body: &str,
) {
    assert_eq!(split_page(text), (block, body));
}

/// Checks that counts include the heading and index rows and omit only closed frontmatter.
#[test]
fn body_counts_start_after_the_closing_fence() {
    let body = "# Tea\n[[a|b]]: Two\u{1f}words.\n***\n";
    assert_eq!(
        wiki_format::body_words(&format!("---\nname: Tea\n---\n{body}")),
        6
    );
    assert_eq!(
        wiki_format::body_words(&format!("---\nname: Tea\n{body}")),
        9
    );
}

proptest! {
    /// Checks that arbitrary body text survives extraction and rendering byte for byte.
    #[test]
    fn rendering_preserves_the_body(
        eol in prop::sample::select(vec!["\n", "\r\n"]),
        body in prop::collection::vec(any::<char>(), 0..128),
    ) {
        let body: String = body.into_iter().collect();
        let text = format!("---{eol}name: 茶{eol}---{eol}{body}");
        let (page, content) = parse_page(&text);
        prop_assert_eq!(content, body.as_str());
        let block = page.expect("closed block");
        prop_assert_eq!(render_page(&block, content), text);
    }
}
