//! The check of an index's delimiter, the `***` line below its rows, as
//! v1's `_index_missing_marker` makes it, and the shape of a link row that
//! v1's check of a rewritten delimiter reads.
//!
//! An index without its delimiter still reads, since the reader of an index
//! reclaims the run of rows that opens its body, so `map` and `lint` say
//! where one is missing rather than read it as if nothing were wrong.

use std::cell::LazyCell;
use std::collections::HashMap;
use std::sync::LazyLock;

use wiki_format::Index;
use wiki_format::IndexChild;
use wiki_format::IndexDelimiter;
use wiki_format::patterns;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::walk::Folder;

/// The line that ends an index's rows, v1's `index_delimiter`.
pub const DELIMITER: &str = "***";

/// The shape of a link row, with or without a description, as the check of
/// a rewritten delimiter tells a row from the lines around it: coarser than
/// the reader's row, and kept apart from it, since the check classifies
/// damage where the reader reclaims rows. v1 runs it on one line of an
/// index, stripped and with its formatter escapes undone, so its `$` is the
/// line's end.
pub static LINK_ROW_SHAPE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"^\[\[.+?\|.+?\]\](?::\s*.*)?$", Flags::default())
        .expect("the gateway should compile the shape of a link row")
});

/// Reads disputed rows against the listed children. An exact target wins.
/// If several names compose to the same spelling, no one child's words
/// can confirm where the listing ends.
pub(crate) fn parse_index<T>(
    text: &str,
    listed: impl Iterator<Item = (String, T)>,
    desc: impl Fn(&T) -> String,
) -> (Index, IndexDelimiter) {
    let rows = LazyCell::new(|| listed.collect::<HashMap<_, _>>());
    let aliases = LazyCell::new(|| {
        let mut names = HashMap::new();
        for (target, child) in rows.iter() {
            names
                .entry(unicode::nfc(target))
                .and_modify(|entry| *entry = None)
                .or_insert(Some(child));
        }
        names
    });
    wiki_format::parse_index_with(text, DELIMITER, |target| {
        if let Some(child) = rows.get(target) {
            return IndexChild::Listed(desc(child));
        }
        match aliases.get(unicode::nfc(target).as_ref()) {
            Some(Some(child)) => IndexChild::Listed(desc(child)),
            Some(None) => IndexChild::Ambiguous,
            None => IndexChild::Unlisted,
        }
    })
}

/// Returns whether the folder holds entries to link but the index's
/// generated rows lack their delimiter. A delimiter in prose below a
/// formatter's thematic break belongs to the author.
///
/// A folder that holds nothing to link is no index that lost its rows, so
/// an empty wiki is not taken for a damaged one.
pub(crate) fn index_missing_marker(delimiter: IndexDelimiter, folder: &Folder) -> bool {
    match delimiter {
        IndexDelimiter::Literal(_) => false,
        IndexDelimiter::Ambiguous(_) => true,
        _ => !folder.folders.is_empty() || !folder.files.is_empty(),
    }
}

/// Returns whether a thematic break stands where the delimiter of the index
/// `text` belongs, as v1's `_index_mangled_marker` decides: the signature of
/// a Markdown formatter, which rewrites `***` as `---` or `___`, where the
/// index lacks its delimiter.
///
/// The lines past the block are walked: a blank line or a heading of the
/// first level is a gap, a line of a row's shape, its formatter escapes
/// undone, is in the run of rows, and a line directly under a row continues
/// its description. The first thematic break met is the verdict; any other
/// line ends the walk with none. A block that never closes is a truncated
/// index, not a rewritten delimiter.
pub fn index_mangled_marker(text: &str) -> bool {
    let (block, body) = wiki_format::split_page(text);
    if block.is_none()
        && let Some(opener) = text.split('\n').find(|line| !text::strip(line).is_empty())
        && text::strip(text::lstrip_chars(opener, "\u{feff}")) == "---"
    {
        return false;
    }
    // NOTE: The walk is coarser than the reader's reclaim of a run of rows:
    // blank lines and the heading are gaps it walks past, and it undoes every
    // escape, so built on the reader's row it would classify damage
    // otherwise.
    let mut in_run = false;
    let mut gap = true;
    for line in body.split('\n') {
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
