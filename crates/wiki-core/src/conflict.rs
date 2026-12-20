//! The merge conflict markers a file's text holds, which `update` refuses to
//! write over, and the hint lines the merge driver plants beside them.
//!
//! The scans read the raw text, past the masks of code every other check
//! reads through: a conflict can land inside a fenced block, and a line
//! shaped as git's marker is never content a page renders. A page that must
//! show such lines wraps them in a `no-lint` region.

use std::sync::LazyLock;

use wiki_pytext::path;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;

use crate::relative::RelativePath;

/// The end of the line the merge driver plants above a conflict's first
/// marker, v1's `_MERGE_HINT_TAIL`: the line asks to be deleted once the
/// conflict is resolved.
pub(crate) const MERGE_HINT_TAIL: &str = "delete this line when resolving -->";

/// A line git's merge opens or closes a conflict with: seven `<` or `>` or
/// more, which git's `conflict-marker-size` lengthens, then a space or the
/// end of the line. v1 runs it on one line.
pub static CONFLICT_MARKER: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new("^(<{7,}|>{7,})( |$)", Flags::default())
        .expect("the gateway should compile the conflict marker")
});

/// Returns the lines of `text`, each counted from 1, that open or close a
/// merge conflict, as v1's `_conflict_marker_lines` finds them.
pub fn conflict_marker_lines(text: &str) -> Vec<usize> {
    // A marker line opens with a run of seven, so a text with none has no
    // line to scan.
    if !text.contains("<<<<<<<") && !text.contains(">>>>>>>") {
        return Vec::new();
    }
    text.split('\n')
        .enumerate()
        .filter(|(_, line)| CONFLICT_MARKER.match_start(line).is_some())
        .map(|(index, _)| index + 1)
        .collect()
}

/// Returns the lines of `text`, each counted from 1, that hold the merge
/// driver's hint, as v1's `_merge_hint_lines` finds them.
///
/// The hint lands above the first marker, most often inside the
/// frontmatter, where it reads as an authored key that no other check
/// sees, so a resolution that drops the markers and keeps the hint would
/// keep it for good.
pub fn merge_hint_lines(text: &str) -> Vec<usize> {
    // A hint line holds the tail, so a text with none has no line to scan.
    if !text.contains(MERGE_HINT_TAIL) {
        return Vec::new();
    }
    text.split('\n')
        .enumerate()
        .filter(|(_, line)| line.contains(MERGE_HINT_TAIL))
        .map(|(index, _)| index + 1)
        .collect()
}

/// Returns whether `text` holds a merge conflict marker outside the
/// well-formed `no-lint` regions of its code-masked text, as v1's
/// `_refuse_conflicted` judges each file: such a file is one `update`
/// refuses to write over.
pub fn is_conflicted(text: &str) -> bool {
    let markers = conflict_marker_lines(text);
    if markers.is_empty() {
        return false;
    }
    let masked = wiki_format::mask_code(text);
    let suppressed = wiki_format::no_lint_lines(&masked);
    markers.iter().any(|line| !suppressed.contains(line))
}

/// The refusal of a run whose files hold merge conflict markers, in v1's
/// words: a plan would read the markers as authored content and write one
/// side of each conflict away.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "Merge conflict markers in: {}; resolve them and rerun.",
    .files.iter().map(path::diagnostic).collect::<Vec<_>>().join(", ")
)]
pub struct ConflictedError {
    /// Every file that holds a marker, sorted by code point.
    pub files: Vec<String>,
}

/// Refuses a run where any of `conflicted`, the files whose text holds a
/// marker outside a `no-lint` region ([`is_conflicted`]), is given, as v1's
/// `_refuse_conflicted` does: `update` refuses alike whether it writes or
/// checks.
///
/// # Errors
///
/// Returns [`ConflictedError`], which names every such file.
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
