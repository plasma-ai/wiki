//! Unresolved merge conflicts and the hints left by the merge driver.
//!
//! Git can place markers anywhere, even inside fenced code. Scan the raw
//! text for markers, but recognize `no-lint` directives only in prose.

pub use wiki_format::conflict_marker_lines;
pub use wiki_format::patterns::CONFLICT_MARKER;
use wiki_pytext::path;

use crate::relative::RelativePath;

/// Both repair hints in `merge_index.sh` end with this text.
const MERGE_HINT_TAIL: &str = "delete this line when resolving -->";

/// Returns the one-based line numbers of the merge driver's repair hints.
///
/// A hint can survive resolution inside the frontmatter, where other
/// checks may treat it as an authored field.
pub fn merge_hint_lines(text: &str) -> Vec<usize> {
    if !text.contains(MERGE_HINT_TAIL) {
        return Vec::new();
    }
    text.split('\n')
        .enumerate()
        .filter(|(_, line)| line.contains(MERGE_HINT_TAIL))
        .map(|(index, _)| index + 1)
        .collect()
}

/// Returns whether a conflict marker lies outside a complete `no-lint` region.
pub fn is_conflicted(text: &str) -> bool {
    let markers = conflict_marker_lines(text);
    if markers.is_empty() {
        return false;
    }
    let masked = wiki_format::mask_code(text);
    let suppressed = wiki_format::no_lint_lines(&masked, text);
    markers.iter().any(|line| !suppressed.contains(line))
}

/// Files that cannot be updated without risking loss of one side of a conflict.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "Merge conflict markers in: {}; resolve them and rerun.",
    .files.iter().map(path::diagnostic).collect::<Vec<_>>().join(", ")
)]
pub struct ConflictedError {
    /// Every file that holds a marker, sorted by code point.
    pub files: Vec<String>,
}

/// Reports every conflicted file on both checks and writes.
pub(crate) fn refuse_conflicted<'p>(
    conflicted: impl IntoIterator<Item = &'p RelativePath>,
) -> Result<(), ConflictedError> {
    let mut files: Vec<String> = conflicted
        .into_iter()
        .map(|path| path.as_str().to_owned())
        .collect();
    if files.is_empty() {
        return Ok(());
    }
    // NOTE: The bytes of UTF-8 sort as its code points do.
    files.sort_unstable();
    Err(ConflictedError { files })
}
