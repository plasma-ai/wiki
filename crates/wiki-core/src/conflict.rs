//! The merge conflict markers a file's text holds, which `update` refuses to
//! write over.
//!
//! The scan reads the raw text, past the masks of code every other check
//! reads through: a conflict can land inside a fenced block, and a line
//! shaped as git's marker is never content a page renders. A page that must
//! show such lines wraps them in a `no-lint` region.

use std::sync::LazyLock;

use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;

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
