//! The boundary between a generated link block and authored prose.

use test_case::test_case;
use wiki_format::Index;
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
    let page = format!(
        "# Tea\n\n\\[\\[leaf\\_tea|Tea\\]\\]: Use a\\_b \\[here\\].\n  More.\n\
         {stop}Body.\n[[keep|this]]"
    );
    let index = parse_index(&page, "***");
    assert_eq!(
        index.links,
        [Link {
            target: "leaf_tea".to_owned(),
            label: "Tea".to_owned(),
            desc: "Use a\\_b \\[here\\].\n  More.".to_owned(),
        }]
    );
    assert_eq!(index.user_content, "Body.\n[[keep|this]]");
}

/// Checks that a parent row cannot absorb the introduction when the delimiter is missing.
#[test]
fn prose_can_follow_a_parent_row_without_a_gap() {
    let index = parse_index("# Tea\n\n[[_index|..]]\nIntro.\n\n[[a|b]]", "***");
    assert_eq!(index.links.len(), 1);
    assert_eq!(index.user_content, "Intro.\n\n[[a|b]]");
}

/// Checks that a body beginning with prose stays whole when the delimiter is missing.
#[test]
fn a_later_link_run_is_prose() {
    let index = parse_index("# Tea\n\nProse.\n\n[[a|b]]\n---\nTail.", "***");
    assert!(index.links.is_empty());
    assert_eq!(index.user_content, "Prose.\n\n[[a|b]]\n---\nTail.");
}

/// Checks that a later delimiter in prose cannot extend a row past a damaged delimiter.
#[test_case("\n---" ; "dashes")]
#[test_case("___" ; "underscores after a wrapped row")]
#[test_case("\n****" ; "asterisks")]
fn a_rewritten_delimiter_keeps_the_following_prose(line: &str) {
    let prose = "Intro.  \n\n[[sample|sample]]: Example.\n\n***\n\nTail.";
    let page = format!("# Tea\n\n\\[\\[tea|tea\\]\\]: First.\ncontinued.\n{line}\n\n{prose}\n");
    let index = parse_index(&page, "***");
    assert_eq!(index.links.len(), 1);
    assert_eq!(index.links[0].desc, "First.\ncontinued.");
    assert_eq!(index.user_content, prose);
}

/// Checks that a formatter can damage the delimiter even when the index has no links.
#[test]
fn an_empty_listing_keeps_the_break_in_its_prose() {
    let prose = "Intro.\n\n[[sample|sample]]: Example.\n\n***\n\nEnd.";
    let page = format!("\n# Tea\n\n---\n\n{prose}\n");
    let lines: Vec<_> = page.split('\n').collect();
    assert_eq!(Index::delimiter_line(&lines, "***"), None);
    let index = parse_index(&page, "***");
    assert!(index.links.is_empty());
    assert_eq!(index.user_content, prose);
}

/// Checks that a break between the paragraphs of a description cannot start the prose.
#[test]
fn a_break_between_rows_stays_in_the_description() {
    let page = "[[_index|..]]\n\n[[a|a]]: First.\n\n---\n\nSecond.\n\n[[b|b]]: B.\n\n***\n\nBody.";
    let lines: Vec<_> = page.split('\n').collect();
    assert_eq!(Index::delimiter_line(&lines, "***"), Some(10));
    let index = parse_index(page, "***");
    assert_eq!(index.links.len(), 3);
    assert_eq!(index.links[1].desc, "First.\n\n---\n\nSecond.");
    assert_eq!(index.links[2].desc, "B.");
    assert_eq!(index.user_content, "Body.");
}

/// Checks that a short conflict quoted in a description cannot block a later update.
#[test]
fn description_markers_stay_literal() {
    let desc = "Example.\n<<<< ours\nTea.\n====\nCoffee.\n>>>> theirs";
    let escaped = wiki_format::escape_desc(desc, "***");
    assert_eq!(
        escaped,
        "Example.\n\\<<<< ours\nTea.\n====\nCoffee.\n\\>>>> theirs"
    );
    assert_eq!(wiki_format::escape_desc(&escaped, "***"), escaped);
}

/// Checks that an attached break stays in the description and ordinary examples remain literal.
#[test]
fn continuations_only_escape_structural_lines() {
    let desc = "<<<<<<< first\n---\n<<<<<<<word\n>>>>>>\n<!-- note -->\n\n___\n>>>>>>>> branch";
    let escaped = wiki_format::escape_desc(desc, "***");
    assert_eq!(
        escaped,
        "<<<<<<< first\n---\n<<<<<<<word\n>>>>>>\n<!-- note -->\n\n\\___\n\\>>>>>>>> branch"
    );
    let index = parse_index(&format!("[[tea|tea]]: {escaped}\n\n***\n\nIntro."), "***");
    assert_eq!(index.links[0].desc, escaped);
    assert_eq!(index.user_content, "Intro.");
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
