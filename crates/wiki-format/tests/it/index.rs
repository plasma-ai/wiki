//! The boundary between a generated link block and authored prose.

use test_case::test_case;
use wiki_format::Link;
use wiki_format::parse_index;
use wiki_format::render_index;

/// Checks that preamble prose moves below the delimiter and wrapped descriptions stay on their rows.
#[test]
fn rendering_keeps_paragraphs_and_uses_only_the_first_delimiter() {
    let index = parse_index(
        concat!(
            "---\nname: tea\n---\n",
            "Intro.\n\n# Old\n\nMore.\n",
            "[[_index|..]]: obsolete\n",
            "[[tea/black|black]]:\n  Dark.   \n\nSecond paragraph.\n\n",
            "[[tea/green|green]]\n",
            "***  \n\nBody.  \n***\n[[a|prose]]\n\n"
        ),
        "***",
    );
    assert_eq!(
        index.user_content,
        "Intro.\n\nMore.\n\nBody.  \n***\n[[a|prose]]"
    );
    assert_eq!(
        render_index(
            "Tea",
            &index.frontmatter.expect("closed block"),
            &index.links,
            &index.user_content,
            "***",
        ),
        concat!(
            "---\nname: tea\n---\n\n# Tea\n\n",
            "[[_index|..]]\n\n",
            "[[tea/black|black]]:\n  Dark.\n\nSecond paragraph.\n\n",
            "[[tea/green|green]]: ...\n\n",
            "***\n\nIntro.\n\nMore.\n\nBody.  \n***\n[[a|prose]]\n"
        )
    );
}

/// Checks that an escaped row can be reclaimed but a later prose link cannot.
#[test_case("---\n\n"; "formatter substituted a thematic break")]
#[test_case("\n"; "blank line before prose")]
fn a_missing_delimiter_only_reclaims_the_opening_run(stop: &str) {
    let page =
        format!("# Tea\n\n\\[\\[leaf\\_tea|Tea\\]\\]: First.\n  More.\n{stop}Body.\n[[keep|this]]");
    let index = parse_index(&page, "***");
    assert_eq!(
        index.links,
        [Link {
            target: "leaf_tea".to_owned(),
            label: "Tea".to_owned(),
            desc: "First.\n  More.".to_owned(),
        }]
    );
    assert_eq!(index.user_content, "Body.\n[[keep|this]]");
}

/// Checks that a body beginning with prose stays whole when the delimiter is missing.
#[test]
fn a_later_link_run_is_prose() {
    let index = parse_index("# Tea\n\nProse.\n\n[[a|b]]\n---\nTail.", "***");
    assert!(index.links.is_empty());
    assert_eq!(index.user_content, "Prose.\n\n[[a|b]]\n---\nTail.");
}

/// Checks that a continuation cannot create rows, split the index or trigger another escape.
#[test]
fn a_structural_description_stays_on_one_row() {
    let desc = "***\n  *** \n[[a|b]]: row.\n\\[\\[old|old\\]\\]\n\nDone.";
    let escaped = wiki_format::escape_desc(desc, "***");
    assert_eq!(
        escaped,
        "***\n  \\*** \n[\\[a|b]]: row.\n[\\[\\[old|old\\]\\]\n\nDone."
    );
    assert_eq!(wiki_format::escape_desc(&escaped, "***"), escaped);
    let index = parse_index(&format!("[[a\\_b|tea]]: {escaped}\n***\nKeep."), "***");
    assert_eq!(
        index.links,
        [Link {
            target: "a\\_b".to_owned(),
            label: "tea".to_owned(),
            desc: "***\n  \\***\n[\\[a|b]]: row.\n[\\[\\[old|old\\]\\]\n\nDone.".to_owned(),
        }]
    );
    assert_eq!(index.user_content, "Keep.");
}
