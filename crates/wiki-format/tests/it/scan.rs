//! Positional rules over the original page and its Markdown masks.

use std::collections::BTreeSet;

use wiki_format::ControlCharacter;
use wiki_format::Region;
use wiki_format::RegionError;
use wiki_format::mask_code;
use wiki_format::parse_regions;

/// Checks that a nested start spoils only its own pair and later directives can still match.
#[test]
fn regions_pair_by_directive_and_recover_after_an_error() {
    let page = concat!(
        "`<!-- start: no-lint -->`\n",
        "<!-- start: no-lint -->\n",
        "<!-- start: note -->\n",
        "<!-- start: no-lint -->\n",
        "<!-- end: no-lint -->\n",
        "<!-- end: no-lint -->\n",
        "<!-- start: no-lint -->\n",
        "<!-- end: note -->\n",
        "<!-- end: no-lint -->\n",
        "<!-- start: note -->\n",
    );
    let masked = mask_code(page);
    let found = parse_regions(&masked, page);
    assert_eq!(
        found.regions,
        [
            Region {
                directive: "note",
                lines: 3..=8
            },
            Region {
                directive: "no-lint",
                lines: 7..=9
            },
        ]
    );
    assert_eq!(
        found.errors,
        [
            RegionError::NestedStart {
                directive: "no-lint".to_owned(),
                line: 4
            },
            RegionError::DanglingEnd {
                directive: "no-lint".to_owned(),
                line: 6
            },
            RegionError::DanglingStart {
                directive: "note".to_owned(),
                line: 10
            },
        ]
    );
    assert_eq!(
        wiki_format::no_lint_lines(&masked, page),
        BTreeSet::from([7, 8, 9])
    );
}

/// Checks that a comment left alone by masking code cannot open a region.
#[test]
fn code_beside_a_directive_leaves_its_end_unpaired() {
    let page = "`example` <!-- start: no-lint -->\ntext\n<!-- end: no-lint -->";
    let masked = mask_code(page);
    let found = parse_regions(&masked, page);
    assert!(found.regions.is_empty());
    assert_eq!(
        found.errors,
        [RegionError::DanglingEnd {
            directive: "no-lint".to_owned(),
            line: 3
        }]
    );
}

/// Checks that both formatter escapes are damage and an escaped index continuation is safe.
#[test]
fn escaped_wikilinks_are_reported_once_per_damaged_line() {
    let text = "茶 \\[[a]] \\[[b]]\n[\\[ok]]\n\\[\\[escaped]]\n`\\[[sample]]`";
    assert_eq!(
        wiki_format::escaped_wikilink_lines(&mask_code(text)),
        [1, 3]
    );
}

/// Checks that a split word reports its first line while a suspended hyphen stays valid.
#[test]
fn word_breaks_respect_suspended_hyphens() {
    let text =
        "café- \n  noir\nshort-\nand long-term\nleft-\nor right-\nnor bottom\nword-\n# heading";
    assert_eq!(wiki_format::hyphen_dangle_lines(text), [1]);
}

/// Checks that a bullet breaking a paragraph is flagged only when it begins the source line.
#[test]
fn wrapped_markers_consider_the_unmasked_page() {
    let text = concat!(
        "Paragraph\n",
        "`x` - inline\n",
        "Next paragraph\n",
        "- first item\n",
        "  `code`\n",
        "  wrapped item\n",
        "  * nested\n",
        "\n",
        "New paragraph\n",
        "+ broken\n",
        "\n",
        "desc: |-\n",
        "  - example\n",
    );
    assert_eq!(
        wiki_format::wrapped_marker_lines(&mask_code(text), text),
        [4, 10]
    );
}

/// Checks that controls in code retain file lines and a form feed never advances the line.
#[test]
fn controls_follow_raw_source_order() {
    let text = "a\tb\n`\x0crac\x7f`\n\x0c";
    assert_eq!(
        wiki_format::control_characters(text),
        [
            ControlCharacter {
                line: 2,
                character: '\x0c'
            },
            ControlCharacter {
                line: 2,
                character: '\x7f'
            },
            ControlCharacter {
                line: 3,
                character: '\x0c'
            },
        ]
    );
}
