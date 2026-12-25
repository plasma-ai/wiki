//! Delimiter checks for generated index rows.
//!
//! A missing delimiter still lets readers recover an opening run of rows.
//! Map and lint report the damage even when recovery succeeds.

use std::borrow::Cow;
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

/// The line separating generated index rows from authored text.
pub const DELIMITER: &str = "***";

/// The shape of a link row with an optional description.
///
/// The damage check strips each line and undoes all formatter escapes.
/// It accepts more shapes than the parser can safely recover as rows.
pub static LINK_ROW_SHAPE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"^\[\[.+?\|.+?\]\](?::\s*.*)?$", Flags::default())
        .expect("the link row pattern should compile")
});

/// Consults listed children only when a break could be part of a row.
///
/// An exact target wins. A shared Unicode spelling cannot identify the
/// child whose description would confirm the boundary.
pub(crate) fn parse_index<T>(
    text: &str,
    listed: impl Iterator<Item = (String, T)>,
    desc: impl Fn(&T) -> String,
) -> (Index, IndexDelimiter) {
    let rows = LazyCell::new(|| listed.collect::<HashMap<_, _>>());
    let aliases = LazyCell::new(|| unique_aliases(rows.iter(), |(target, _)| target.as_str()));
    wiki_format::parse_index_with(text, DELIMITER, |target| {
        if let Some(child) = rows.get(target) {
            return IndexChild::Listed(desc(child));
        }
        match aliases.get(unicode::nfc(target).as_ref()) {
            Some(Some((_, child))) => IndexChild::Listed(desc(child)),
            Some(None) => IndexChild::Ambiguous,
            None => IndexChild::Unlisted,
        }
    })
}

/// Groups targets by composed spelling. A collision rules out every
/// candidate, even if a later one happens to match a row.
pub(crate) fn unique_aliases<'a, T>(
    items: impl Iterator<Item = T>,
    target: impl Fn(&T) -> &'a str,
) -> HashMap<Cow<'a, str>, Option<T>> {
    let mut aliases = HashMap::new();
    for item in items {
        aliases
            .entry(unicode::nfc(target(&item)))
            .and_modify(|entry| *entry = None)
            .or_insert(Some(item));
    }
    aliases
}

/// Reports an ambiguous boundary even in an empty folder. Otherwise a
/// missing or rewritten delimiter matters only when there are rows to link.
pub(crate) fn index_missing_marker(delimiter: IndexDelimiter, has_children: bool) -> bool {
    match delimiter {
        IndexDelimiter::Literal(_) => false,
        IndexDelimiter::Ambiguous(_) => true,
        IndexDelimiter::Rewritten(_) | IndexDelimiter::Missing => has_children,
    }
}

/// Returns whether a thematic break could be a formatter's rewrite of `***`.
///
/// Blank lines and level-one headings separate rows. Other text can only
/// continue a row until the next gap. Prose outside a row ends the search.
pub fn index_mangled_marker(text: &str) -> bool {
    let (block, body) = wiki_format::split_page(text);
    // A frontmatter opener without a closing fence signals truncation.
    if block.is_none()
        && let Some(opener) = text.split('\n').find(|line| !text::strip(line).is_empty())
        && wiki_format::is_opening_fence(opener)
    {
        return false;
    }
    let mut in_row = false;
    for line in body.split('\n') {
        let stripped = text::strip(line);
        if stripped.is_empty() || patterns::H1_LINE.match_start(stripped).is_some() {
            in_row = false;
            continue;
        }
        // FORMATTER_ESCAPE matches a backslash followed by the escaped character.
        let candidate =
            patterns::FORMATTER_ESCAPE.sub_with(stripped, |escape| &escape.as_str()[1..]);
        if LINK_ROW_SHAPE.match_start(&candidate).is_some() {
            in_row = true;
        } else if patterns::THEMATIC_BREAK.fullmatch(stripped).is_some() {
            return true;
        } else if !in_row {
            return false;
        }
    }
    false
}
