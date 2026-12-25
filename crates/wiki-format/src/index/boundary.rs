//! Recovery of a damaged delimiter between generated rows and authored prose.
//!
//! A formatter can turn the delimiter into a thematic break. A later literal
//! delimiter can belong to the prose, and a break between rows can belong to
//! a description. A writer must leave both sides intact if neither reading
//! can be ruled out.

use std::collections::HashSet;
use std::iter;

use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::PLACEHOLDER;
use crate::index;
use crate::index::IndexChild;
use crate::index::IndexDelimiter;
use crate::index::Link;
use crate::is_authored;
use crate::patterns;

/// Only a folder listing resolves Unicode aliases. A merge compares exact
/// targets against the common base. Without either, only row shape is known.
pub(super) enum Descriptions<'a> {
    RowsOnly,
    Listing(&'a mut dyn FnMut(&str) -> IndexChild),
    MergeBase(&'a mut dyn FnMut(&str) -> Option<String>),
}

impl Descriptions<'_> {
    pub(super) fn boundary(mut self, body: &[&str], delimiter: &str) -> IndexDelimiter {
        let literal = body.iter().position(|line| text::rstrip(line) == delimiter);
        let fallback = literal.map_or(IndexDelimiter::Missing, IndexDelimiter::Literal);
        let body = &body[..literal.unwrap_or(body.len())];

        let before = index::skip_blank(body);
        let rows = index::opening_rows(before);
        let Some((&first, rest)) = rows.split_first() else {
            return fallback;
        };
        // A break just below the heading can end an empty listing.
        let has_heading = rows.len() < before.len();
        if has_heading && literal.is_some() && thematic_break(first) {
            return self.leading_break(body.len() - rows.len(), rest);
        }

        // Only a literal delimiter permits a preamble before the first row.
        let candidates = if literal.is_some() { rows } else { &rows[..1] };
        let Some((first_row, opening)) = candidates
            .iter()
            .enumerate()
            .find_map(|(i, line)| Some((i, index::match_link_row(line)?)))
        else {
            return fallback;
        };
        let rows = &rows[first_row..];
        // A parent has no description. Prose before the next row means
        // the later delimiter belongs to the author.
        if opening.label == ".." {
            let next = index::skip_blank(&rows[1..]);
            if let Some((&line, rest)) = next.split_first()
                && index::match_link_row(line).is_none()
            {
                if literal.is_some() && thematic_break(line) {
                    return self.leading_break(body.len() - next.len(), rest);
                }
                return IndexDelimiter::Missing;
            }
        }
        let start = body.len() - rows.len();
        self.check_breaks(body, start, delimiter, fallback)
    }

    /// A break after the heading or parent row could separate an asset
    /// from its only description.
    fn leading_break(&mut self, at: usize, rest: &[&str]) -> IndexDelimiter {
        if !matches!(self, Self::RowsOnly)
            && rest
                .iter()
                .filter_map(|line| described_row(line))
                .any(|row| match self.lookup(&row.target) {
                    Some(IndexChild::Listed(desc)) => !is_authored(&desc),
                    Some(IndexChild::Ambiguous) => true,
                    Some(IndexChild::Unlisted) | None => false,
                })
        {
            return IndexDelimiter::Ambiguous(at);
        }
        IndexDelimiter::Rewritten(at)
    }

    /// All positions refer to the body, up to but excluding the literal
    /// delimiter. Each comparison consumes lines through the next candidate
    /// row so a second break in the same description is considered with it.
    fn check_breaks(
        &mut self,
        body: &[&str],
        start: usize,
        delimiter: &str,
        fallback: IndexDelimiter,
    ) -> IndexDelimiter {
        // An escaped opening row suggests formatter damage even if no blank
        // line separates the break from the preceding paragraph.
        let escaped = text::lstrip(body[start]).starts_with("\\[");
        let mut unique = None;
        let mut lines = start + 1..body.len();
        while let Some(at) = lines
            .find(|&i| (escaped || text::strip(body[i - 1]).is_empty()) && thematic_break(body[i]))
        {
            let next = lines.find_map(|i| {
                if !text::strip(body[i - 1]).is_empty() {
                    return None;
                }
                Some((i, described_row(body[i])?))
            });
            let end = next.as_ref().map_or(body.len(), |(i, _)| *i);
            match self.disputed(&body[..end], at, fallback, escaped, delimiter) {
                Break::Description => continue,
                Break::Boundary(boundary) => return boundary,
                Break::CheckNext => {}
            }

            let Some((i, row)) = next else {
                return IndexDelimiter::Ambiguous(at);
            };
            // Only a complete, unescaped row can confirm the listing.
            let unique = unique.get_or_insert_with(|| self.unique_targets(&body[start..]));
            let complete = index::skip_blank(&body[i + 1..])
                .first()
                .is_none_or(|line| index::match_link_row(line).is_some());
            if !*unique || !complete || !body[i].starts_with("[[") || !self.confirms(&row) {
                return IndexDelimiter::Ambiguous(at);
            }
        }
        fallback
    }

    /// Tests whether the preceding child's description includes the break.
    fn disputed(
        &mut self,
        body: &[&str],
        at: usize,
        fallback: IndexDelimiter,
        escaped: bool,
        delimiter: &str,
    ) -> Break {
        let (start, link) = body[..at]
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, line)| Some((i, index::match_link_row(line)?)))
            .expect("a disputed break follows at least the opening row");
        let lines = iter::once(link.desc.as_str()).chain(body[start + 1..].iter().copied());
        let check_next = match self.lookup(&link.target) {
            Some(IndexChild::Ambiguous) => return Break::Boundary(IndexDelimiter::Ambiguous(at)),
            Some(IndexChild::Listed(desc)) if is_authored(&desc) => {
                // Compare both the original and escaped spellings, ignoring
                // any line wrapping introduced by a formatter.
                let rendered = index::escape_desc(text::strip(&desc), delimiter);
                for candidate in [desc.as_str(), &rendered] {
                    let words = (start..)
                        .zip(lines.clone())
                        .flat_map(|(i, line)| text::split(line).map(move |word| (i, word)));
                    if let Some(decision) = match_description(body, at, candidate, words) {
                        return decision;
                    }
                }
                false
            }
            Some(IndexChild::Unlisted) => false,
            Some(IndexChild::Listed(_)) | None => true,
        };

        if fallback == IndexDelimiter::Missing {
            // Reclaiming the opening run would split a retained description
            // at its first blank line and put the escaped break in the prose.
            if body[start + 1..at].iter().any(|line| {
                text::strip(line)
                    .strip_prefix('\\')
                    .is_some_and(thematic_break)
            }) {
                return Break::Boundary(IndexDelimiter::Ambiguous(at));
            }
            return Break::Boundary(fallback);
        }
        if escaped
            || lines
                .take(at - start)
                .flat_map(text::split)
                .eq([PLACEHOLDER])
        {
            return Break::Boundary(IndexDelimiter::Rewritten(at));
        }
        if check_next {
            Break::CheckNext
        } else {
            Break::Boundary(IndexDelimiter::Ambiguous(at))
        }
    }

    /// A repeated target cannot confirm where the listing ends. Accepting
    /// it could replace the only copy of an asset description.
    fn unique_targets(&self, rows: &[&str]) -> bool {
        let mut targets = HashSet::new();
        rows.iter()
            .filter_map(|line| index::match_link_row(line))
            .all(|link| {
                let target = if matches!(self, Self::Listing(_)) {
                    unicode::nfc(&link.target).into_owned()
                } else {
                    link.target
                };
                targets.insert(target)
            })
    }

    fn confirms(&mut self, row: &Link) -> bool {
        match self.lookup(&row.target) {
            None => true,
            Some(IndexChild::Listed(desc)) => {
                is_authored(&desc) && text::split(&desc).eq(text::split(&row.desc))
            }
            Some(IndexChild::Ambiguous | IndexChild::Unlisted) => false,
        }
    }

    /// `None` means no lookup was available. A failed lookup is `Unlisted`.
    fn lookup(&mut self, target: &str) -> Option<IndexChild> {
        match self {
            Self::RowsOnly => None,
            Self::Listing(child) => Some(child(target)),
            Self::MergeBase(child) => {
                Some(child(target).map_or(IndexChild::Unlisted, IndexChild::Listed))
            }
        }
    }
}

enum Break {
    Description,
    CheckNext,
    Boundary(IndexDelimiter),
}

/// An exact match puts the break in the description. If the next word
/// starts a thematic break, that line can be the replacement delimiter.
fn match_description<'t>(
    body: &[&str],
    at: usize,
    candidate: &str,
    mut words: impl Iterator<Item = (usize, &'t str)>,
) -> Option<Break> {
    for expected in text::split(candidate) {
        let (_, word) = words.next()?;
        if word != expected {
            return None;
        }
    }
    match words.next() {
        None => Some(Break::Description),
        Some((line, _)) if line >= at && thematic_break(body[line]) => {
            Some(Break::Boundary(IndexDelimiter::Rewritten(line)))
        }
        Some(_) => None,
    }
}

/// Only a break at the left margin can replace the delimiter.
fn thematic_break(line: &str) -> bool {
    line.starts_with(['-', '_', '*'])
        && patterns::THEMATIC_BREAK
            .fullmatch(text::rstrip(line))
            .is_some()
}

/// A colon can introduce a wrapped description on the next line.
fn described_row(line: &str) -> Option<Link> {
    let row = index::match_link_row(line)?;
    (!row.desc.is_empty() || text::rstrip(line).ends_with(':')).then_some(row)
}
