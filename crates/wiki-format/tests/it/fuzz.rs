//! Stable runs of the format fuzz target and invariants on damaged pages.

use proptest::prelude::*;
use test_case::test_case;
use wiki_format::Frontmatter;
use wiki_format::fuzz;
use wiki_pytext::text;

/// Draws short fields, interrupted values, Markdown and arbitrary Unicode in the same input.
fn page() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        8 => prop::sample::select(vec![
            "---\n", "...", "\n", "\n\n", "\n  ", "\r\n", "\r", "\t", "\u{85}", "\u{2028}",
            "\u{feff}\u{feff}", "\u{1f}", "😀", "茶", "é", " ", "\nname: ", "\ndesc: ",
            "\ntitle: ", "\ncategory: ", "\ncreated: ", "\nupdated: ", "\ntags: ", "\n- ",
            "? ", ": ", " # ", "\"", "'", "\\", "[", "]", "{", "}", ", ", "&a ", "*a",
            "!!str ", "!<%C0%80> ", "|+", ">-2", "null", "\"k\\nk\": ", "12:30",
            "[[tea|leaf]]: ", "\\[[", "***", "```", "~~~", "`", "    ", "# ",
            "<!-- start: no-lint -->", "<!-- end: no-lint -->",
        ]).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..48).prop_map(|pieces| pieces.concat())
}

proptest! {
    /// Checks that both arbitrary bytes and structured texts pass through the bounded fuzz target.
    #[test]
    fn the_format_entry_points_accept_bounded_input(
        data in prop::collection::vec(any::<u8>(), 0..256),
        text in page(),
    ) {
        prop_assert_eq!(fuzz::check(&data), str::from_utf8(&data).is_ok());
        prop_assert!(fuzz::check(text.as_bytes()));
    }

    /// Checks that writers move complete lines and never discard nonblank lines during cleanup.
    #[test]
    fn sorting_and_blank_line_removal_keep_the_authored_lines(text in page()) {
        let block = Frontmatter::new(format!("---\n{text}\n---"));
        let sorted = block.order();
        let mut original: Vec<_> = block.as_str().split('\n').collect();
        let mut moved: Vec<_> = sorted.as_str().split('\n').collect();
        original.sort_unstable();
        moved.sort_unstable();
        prop_assert_eq!(moved, original);

        let stripped = block.strip_blank_lines();
        let nonblank = |line: &&str| !text::strip(line).is_empty();
        prop_assert!(stripped.as_str().split('\n').filter(nonblank)
            .eq(block.as_str().split('\n').filter(nonblank)));
    }

    /// Checks that source locations are ordered, spans cover whole lines and stamps stay inside them.
    #[test]
    fn edits_stay_inside_their_field(text in page()) {
        let block = Frontmatter::new(text.as_str());
        let lines = text.split('\n').count();
        prop_assert!(block.issues().is_sorted_by_key(|issue| issue.line));
        for issue in block.issues() {
            prop_assert!((1..=lines + 1).contains(&issue.line), "{issue:?}");
        }
        for key in ["name", "desc", "created", "updated"] {
            let Some(span) = block.field_span(key) else {
                continue;
            };
            let before = &text[..span.start];
            let after = &text[span.end..];
            for offset in [span.start, span.end] {
                prop_assert!(offset == 0 || offset == text.len() || text[..offset].ends_with('\n'));
            }
            prop_assert_eq!(block.field_text(key), Some(&text[span]));
            prop_assert_eq!(block.field_line(key), Some(before.matches('\n').count() + 1));
            if matches!(key, "created" | "updated") && let Ok(edited) = block.restamp(key, "# now") {
                prop_assert!(edited.as_str().starts_with(before));
                prop_assert!(edited.as_str().ends_with(after));
            }
        }
    }
}

/// Checks that malformed keys and repeated marks cannot panic a reader or writer.
#[test_case("---\n\"k\\nk\": v\n[a]: b\nc: \"\nk\nk: x\"\n---\n"; "key with a line break")]
#[test_case(
    "---\n\u{feff}\u{feff}\u{feff}\nname: n\ndesc: d\ncreated: c\n  more\nupdated: u\ntitle: |0\n---\nn\n";
    "marked block with an invalid scalar"
)]
fn damaged_pages_reach_every_entry_point(page: &str) {
    assert!(fuzz::check(page.as_bytes()));
}

/// Checks that the size limit counts bytes and includes the last allowed byte.
#[test]
fn the_fuzz_target_stops_at_its_byte_limit() {
    let mut page = "é".repeat(fuzz::LONGEST / 2);
    assert!(fuzz::check(page.as_bytes()));
    page.push('x');
    assert!(!fuzz::check(page.as_bytes()));
}
