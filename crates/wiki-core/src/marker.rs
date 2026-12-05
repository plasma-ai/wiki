//! The checks of an index's delimiter, the `***` line below its rows, as
//! v1's `_index_missing_marker` and `_index_mangled_marker` make them.
//!
//! An index without its delimiter still reads, since the reader of an index
//! reclaims the run of rows that opens its body, so `map` and `lint` say
//! where one is missing rather than read it as if nothing were wrong.

use std::sync::LazyLock;

use wiki_format::patterns;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::text;

use crate::walk::Folder;

/// The line that ends an index's rows, v1's `index_delimiter`.
pub const DELIMITER: &str = "***";

/// The shape of a link row, with or without a description, as the check of
/// a rewritten delimiter tells a row from the lines around it: coarser than
/// the reader's row, and kept apart from it, since the check classifies
/// damage where the reader reclaims rows.
pub static LINK_ROW_SHAPE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"^\[\[.+?\|.+?\]\](?::\s*.*)?$", Flags::default())
        .expect("the gateway should compile the shape of a link row")
});

/// Returns whether the index `text` of the folder `folder` lacks its
/// delimiter, as v1's `_index_missing_marker` decides: where the folder
/// holds a folder or a file a row would link, and no line of the index,
/// less the white space after it, is the delimiter.
///
/// A folder that holds nothing to link is no index that lost its rows, so
/// an empty wiki is not taken for a damaged one.
pub fn index_missing_marker(text: &str, folder: &Folder) -> bool {
    if folder.folders.is_empty() && folder.files.is_empty() {
        return false;
    }
    !text.split('\n').any(|line| text::rstrip(line) == DELIMITER)
}

/// Returns whether a thematic break stands where the delimiter of the index
/// `text` belongs, as v1's `_index_mangled_marker` decides: a formatter
/// rewrites `***` as `---` or `___`, so such a line straight after the run
/// of rows that opens the body, or after its heading where it has no rows,
/// is a delimiter a formatter damaged and not one a hand deleted.
///
/// It is asked only of an index that lacks its delimiter. A frontmatter
/// block that never closes leaves its own `---` first, which is a cut
/// index and no rewritten delimiter.
pub fn index_mangled_marker(text: &str) -> bool {
    let lines: Vec<&str> = text.split('\n').collect();
    let line_number =
        wiki_format::extract_frontmatter(&lines).map_or(0, |(_, line_number)| line_number);
    let opener = lines
        .iter()
        .find(|line| !text::strip(line).is_empty())
        .copied()
        .unwrap_or_default();
    if (line_number == 0) && (text::strip(text::lstrip_chars(opener, "\u{feff}")) == "---") {
        return false;
    }
    // Walk past the heading and the run of rows, with a formatter's escapes
    // undone and a line straight below a row read as its description, to
    // the line that stands where the delimiter belongs.
    let mut in_run = false;
    let mut gap = true;
    for line in &lines[line_number..] {
        let stripped = text::strip(line);
        if stripped.is_empty() || patterns::H1_LINE.match_start(stripped).is_some() {
            gap = true;
            continue;
        }
        let candidate =
            patterns::FORMATTER_ESCAPE.sub_with(stripped, |escape| &escape.as_str()[1..]);
        if LINK_ROW_SHAPE.match_start(&candidate).is_some() {
            in_run = true;
            gap = false;
            continue;
        }
        if patterns::THEMATIC_BREAK.fullmatch(stripped).is_some() {
            return true;
        }
        if in_run && !gap {
            continue;
        }
        return false;
    }
    false
}
