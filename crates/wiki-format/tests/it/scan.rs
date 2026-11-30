//! Tests for the scans `lint` runs over the lines of a page: what the
//! function differential cannot show.
//!
//! The differential holds each scan to v1 on drawn pages and on every index
//! of the corpora, so these tests pin the rest: that no text makes a scan
//! panic, a raw text with fewer lines than its masked one included, which no
//! caller gives, and that every line a scan names is a line of its text.

use proptest::prelude::*;

/// Returns the pieces a drawn page is made of: the directives of a region,
/// well and badly formed, escaped wikilinks, hyphens and the words after
/// them, list markers and the lines a bullet may stand under, control
/// characters, line breaks, characters of every width in UTF-8, and whatever
/// else a text holds.
fn page() -> impl Strategy<Value = String> {
    let marks = vec![
        "<!-- start: no-lint -->",
        "<!-- end: no-lint -->",
        "<!-- start: a -->",
        "<!-- end: a -->",
        "<!-- start:",
        " -->",
        "\\[\\[",
        "\\[[",
        "[",
        "-",
        "and ",
        "x",
        "- ",
        "* ",
        "1. ",
        "#",
        "> ",
        "|",
        "***",
        "k: |",
        "\u{c}",
        "\u{1}",
        "\u{7f}",
        "\t",
        "\n",
        "\n",
        "\n",
        " ",
        "\r",
    ];
    let others = vec![
        "a",
        "\u{e9}",
        "\u{b2}",
        "\u{4e2d}",
        "\u{1f600}",
        "\u{3000}",
        "\u{661}",
    ];
    let piece = prop_oneof![
        6 => prop::sample::select(marks).prop_map(str::to_owned),
        2 => prop::sample::select(others).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..48).prop_map(|pieces| pieces.concat())
}

/// Returns whether each of `found` is a line of a text of `count` lines,
/// in order, none twice.
fn lines_in_order(found: &[usize], count: usize) -> bool {
    found.windows(2).all(|pair| pair[0] < pair[1])
        && found.iter().all(|line| (1..=count).contains(line))
}

proptest! {
    /// Checks that every line a scan names is a line of its text, that a
    /// region runs forward, and that a control character is neither a tab
    /// nor a line feed.
    #[test]
    fn a_scan_names_lines_of_its_text(masked in page(), text in page()) {
        let count = masked.split('\n').count();
        let regions = wiki_format::parse_regions(&masked);
        for region in &regions.regions {
            prop_assert!(region.lines.start() < region.lines.end(), "{region:?}");
            prop_assert!(*region.lines.end() <= count, "{region:?}");
        }
        let no_lint = wiki_format::no_lint_lines(&masked);
        prop_assert!(no_lint.iter().all(|line| (1..=count).contains(line)));
        let escaped = wiki_format::escaped_wikilink_lines(&masked);
        prop_assert!(lines_in_order(&escaped, count), "{escaped:?}");
        let dangles = wiki_format::hyphen_dangle_lines(&masked);
        prop_assert!(lines_in_order(&dangles, count.saturating_sub(1)), "{dangles:?}");
        let markers = wiki_format::wrapped_marker_lines(&masked, &masked);
        prop_assert!(lines_in_order(&markers, count), "{markers:?}");
        let markers = wiki_format::wrapped_marker_lines(&masked, &text);
        prop_assert!(lines_in_order(&markers, count), "{markers:?}");
        let controls = wiki_format::control_characters(&masked);
        prop_assert!(controls.windows(2).all(|pair| pair[0].line <= pair[1].line));
        for control in controls {
            prop_assert!((1..=count).contains(&control.line), "{control:?}");
            prop_assert!(!matches!(control.character, '\t' | '\n'), "{control:?}");
        }
    }
}
