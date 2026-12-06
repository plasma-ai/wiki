//! Tests for the scans of a file for merge conflict markers and for the
//! merge driver's hint. Each is held to v1's by the probe on the corpora and
//! on drawn pages; these tests pin the lines each finds on a page of each
//! shape.

use wiki_core::conflict;

/// Checks the lines the hint scan finds: each line that holds the hint's
/// tail, wherever it stands, and none in a text that holds no tail or a
/// tail cut short.
#[test]
fn the_hint_scan_finds_each_line_that_holds_the_tail() {
    let cases: [(&str, &[usize]); 3] = [
        (
            "---\n<!-- redo the merge, and delete this line when resolving -->\nname: c\n---\n",
            &[2],
        ),
        (
            "a delete this line when resolving -->\n\nb delete this line when resolving -->",
            &[1, 3],
        ),
        ("# c\n\ndelete this line when resolving --\n", &[]),
    ];
    for (text, lines) in cases {
        assert_eq!(conflict::merge_hint_lines(text), lines, "{text:?}");
    }
}
