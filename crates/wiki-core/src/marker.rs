//! The check of an index's delimiter, the `***` line below its rows, as
//! v1's `_index_missing_marker` makes it, and the shape of a link row that
//! v1's check of a rewritten delimiter reads.
//!
//! An index without its delimiter still reads, since the reader of an index
//! reclaims the run of rows that opens its body, so `map` and `lint` say
//! where one is missing rather than read it as if nothing were wrong.

use std::sync::LazyLock;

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
