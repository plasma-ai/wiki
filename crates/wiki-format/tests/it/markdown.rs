//! Markdown masks and the first editable heading.

use proptest::prelude::*;
use test_case::test_case;
use wiki_format::Heading;
use wiki_format::find_heading;
use wiki_format::mask_code;
use wiki_format::mask_comments;
use wiki_format::mask_indented_code;
use wiki_format::replace_heading;

/// Checks that shorter, mismatched or annotated fences leave the sample heading protected.
#[test]
fn only_the_first_unfenced_h1_is_replaced() {
    let sample = "   ~~~~md\n~~~\n````\n~~~~ more\n# Sample\n~~~~~\n    # Code\n";
    let text = format!("{sample}  # `茶`\n# Next");
    assert_eq!(
        find_heading(&text),
        Some(Heading {
            line: 7,
            title: "`茶`"
        })
    );
    assert_eq!(
        replace_heading(&text, "Menu"),
        format!("{sample}# Menu\n# Next")
    );
}

/// Checks that adoption and repair agree on the heading outside comments and code.
#[test_case("  <!--\n# Private\n~~~\n-->\n"; "fence in a comment")]
#[test_case("```\n<!--\n```\n"; "comment in a fence")]
#[test_case("<!-->\n"; "empty comment")]
#[test_case("   <!--->\n"; "empty comment with a dash")]
#[test_case("Example: `<!--`\n<!-- note -->\n"; "inline code and a complete comment")]
fn comments_and_code_cannot_hide_the_first_heading(before: &str) {
    let page = format!("{before}# `Tea`\n# Next");
    assert_eq!(find_heading(&page).expect("heading").title, "`Tea`");
    assert_eq!(
        replace_heading(&page, "Menu"),
        format!("{before}# Menu\n# Next")
    );
}

/// Checks that a backtick in the info string prevents a fence and an open fence protects to EOF.
#[test_case("```language`\n# Page", "```language`\n# New"; "backtick in info string")]
#[test_case("```\n# Page", "```\n# Page"; "unclosed fence")]
#[test_case("<!--\n# Page", "<!--\n# Page"; "unclosed comment")]
#[test_case("## Page\n#\n# ", "## Page\n#\n# "; "no heading text")]
fn fences_and_heading_syntax_decide_what_gets_replaced(text: &str, expected: &str) {
    assert_eq!(replace_heading(text, "New"), expected);
}

/// Checks that code and comment masks blank only the matched text and preserve every line break.
#[test]
fn code_spans_match_run_lengths_but_never_cross_a_blank_line() {
    let source = "茶 ``a`\nb`` x `y`\n`keep\n \t\nthis`\n~~~\n# sample\n~~~\na<!--x\ny-->b";
    let code = mask_code(source);
    assert_eq!(code, "茶 \n x \n`keep\n \t\nthis`\n\n\n\na<!--x\ny-->b");
    assert_eq!(
        mask_comments(&code),
        "茶 \n x \n`keep\n \t\nthis`\n\n\n\na\nb"
    );
}

/// The dashes in an empty comment also close it. A later comment must
/// not hide the prose in between.
#[test_case("<!-->")]
#[test_case("<!--->")]
fn empty_comments_leave_the_next_link_visible(empty: &str) {
    let text = format!("{empty}\nSee [[tea]].\n<!-- note -->");
    assert_eq!(mask_comments(&text), "\nSee [[tea]].\n");
}

/// Checks that a fence opens only outside a comment and a comment only outside a fence.
#[test_case("~~~text")]
#[test_case("```")]
fn the_outer_block_decides_which_delimiter_closes_it(fence: &str) {
    let text = format!("   <!--\n{fence}\n-->\nSee [[tea]].\n~~~\n<!--\n~~~\nSee [[cake]].");
    let code = mask_code(&text);
    assert_eq!(
        mask_comments(&code),
        "   \n\n\nSee [[tea]].\n\n\n\nSee [[cake]]."
    );
}

/// Checks that an unmatched opener leaves later fenced examples masked.
#[test]
fn an_unfinished_comment_cannot_expose_a_code_sample() {
    let text = "<!-- note -->\n<!-- open\n~~~\n[[sample]]\n~~~\nSee [[tea]].";
    let code = mask_code(text);
    assert_eq!(mask_comments(&code), "\n<!-- open\n\n\n\nSee [[tea]].");
}

/// Checks that a four-column indentation after a blank line starts code only outside a list.
#[test]
fn indented_list_and_paragraph_continuations_remain_visible() {
    let text = "\tcode\n    more\n\n1. Tea\n\n\titem\nParagraph\n    wraps\n\n  \tcode\nEnd";
    assert_eq!(
        mask_indented_code(text),
        "\n\n\n1. Tea\n\n\titem\nParagraph\n    wraps\n\n\nEnd"
    );
}

proptest! {
    /// Checks that composing masks preserves line numbers even with unmatched delimiters.
    #[test]
    fn masks_never_renumber_the_source(
        pieces in prop::collection::vec(
            prop::sample::select(vec![
                "`", "``", "```", "~~~", "<!--", "-->", "\n", "\n\n",
                "    ", "\t", "- ", "1. ", "# ", "茶", "é", " ", "\r", "\u{2028}",
            ]),
            0..48,
        ),
    ) {
        let text = pieces.concat();
        let code = mask_code(&text);
        let comments = mask_comments(&code);
        let masked = mask_indented_code(&comments);
        for stage in [code.as_ref(), comments.as_ref(), masked.as_ref()] {
            prop_assert_eq!(stage.matches('\n').count(), text.matches('\n').count());
        }
    }
}
