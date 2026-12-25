//! Character limits for excerpts and the byte limit for a complete response.

use std::mem;
use std::ops::Range;
use std::slice;

use crate::evidence::EvidenceHit;

const ELLIPSIS: &str = "...";

/// Fits ranked hits to a byte limit, giving each page one passage first.
///
/// `measure` counts the entire serialized response, including the truncation
/// flag and any final newline. Adding a page must never reduce the size.
/// The extra bytes for another passage on a page must be independent of
/// the other pages.
///
/// Returns the retained hits and whether the limit cut the result, or
/// `None` if even the empty response would exceed the limit.
pub fn enforce_byte_budget(
    mut hits: Vec<EvidenceHit>,
    max_bytes: usize,
    measure: impl Fn(&[EvidenceHit], bool) -> usize,
) -> Option<(Vec<EvidenceHit>, bool)> {
    if measure(&hits, false) <= max_bytes {
        return Some((hits, false));
    }
    let truncated_size = |hits: &[EvidenceHit]| measure(hits, true);
    if hits.is_empty() || truncated_size(&[]) > max_bytes {
        return None;
    }

    // Find the longest ranked prefix that fits, including any change in
    // the width of the result count in the summary.
    let mut tails = Vec::with_capacity(hits.len());
    for (i, hit) in hits.iter_mut().enumerate() {
        let tail = hit.passages.split_off(hit.passages.len().min(1));
        tails.push((i + 1, tail.into_iter()));
    }
    let keep = tails.partition_point(|&(end, _)| truncated_size(&hits[..end]) <= max_bytes);
    let page_size = |hit: &EvidenceHit| truncated_size(slice::from_ref(hit));
    if keep == 0 {
        let first = clip_first_hit(hits.swap_remove(0), max_bytes, page_size);
        return Some((first.into_iter().collect(), true));
    }
    hits.truncate(keep);

    // Try one passage per page until a whole round adds nothing. With the
    // page count fixed, only the page gaining a passage needs remeasuring.
    let mut available = max_bytes - truncated_size(&hits);
    loop {
        let mut added = false;
        for (hit, (_, tail)) in hits.iter_mut().zip(&mut tails) {
            let Some(passage) = tail.next() else {
                continue;
            };
            let before = page_size(hit);
            hit.passages.push(passage);
            let extra = page_size(hit) - before;
            if extra > available {
                hit.passages.pop();
            } else {
                available -= extra;
                added = true;
            }
        }
        if !added {
            return Some((hits, true));
        }
    }
}

/// Fits an excerpt around the match. Escaping depends on the actual
/// string, so measure each candidate in the final output format.
fn clip_first_hit(
    mut hit: EvidenceHit,
    max_bytes: usize,
    page_size: impl Fn(&EvidenceHit) -> usize,
) -> Option<EvidenceHit> {
    let passage = hit.passages.first_mut()?;
    // Drop derived dates before cutting their source text. This alone
    // can free enough space to retain the complete excerpt.
    if !passage.resolved_dates.is_empty() {
        passage.resolved_dates.clear();
        if page_size(&hit) <= max_bytes {
            return Some(hit);
        }
    }
    let passage = &mut hit.passages[0];
    let original = mem::take(&mut passage.text);
    let anchor = passage.anchor.clone();
    // Search character limits down to a single character of the match.
    // The byte lengths bound the search without an extra scan of the text.
    let mut low = 1_usize;
    let mut high = original.len().min(max_bytes);
    let mut best = None;
    while low <= high {
        let chars = low.midpoint(high);
        let clip = clip_around(&original, anchor.clone(), chars);
        hit.passages[0].text = clip.text;
        if page_size(&hit) <= max_bytes {
            best = Some((mem::take(&mut hit.passages[0].text), clip.anchor));
            low = chars + 1;
        } else {
            high = chars - 1;
        }
    }
    let (text, anchor) = best?;
    hit.passages[0].text = text;
    hit.passages[0].anchor = anchor;
    Some(hit)
}

/// A single window, with the match in display bytes and the verbatim
/// range in source bytes (excluding any added ellipses).
pub(crate) struct Clip {
    pub(crate) text: String,
    pub(crate) anchor: Range<usize>,
    pub(crate) source: Range<usize>,
}

/// Keeps the match in view even if a single line consumes the entire budget.
/// Both the anchor and each cut are UTF-8 boundaries.
pub(crate) fn clip_around(value: &str, anchor: Range<usize>, max_chars: usize) -> Clip {
    if value.chars().nth(max_chars).is_none() {
        return Clip {
            text: value.to_owned(),
            anchor,
            source: 0..value.len(),
        };
    }
    let width = value[anchor.clone()].chars().count();
    if width > max_chars {
        let text: String = value[anchor.start..].chars().take(max_chars).collect();
        let end = text.len();
        return Clip {
            text,
            anchor: 0..end,
            source: anchor.start..anchor.start + end,
        };
    }
    // Reserve both markers together, even when the excerpt reaches one edge.
    // An empty anchor still needs room for one character of context.
    let marker_chars = 2 * ELLIPSIS.chars().count();
    let markers = max_chars >= width.max(1) + marker_chars;
    let room = if markers {
        max_chars - marker_chars
    } else {
        max_chars
    };
    let mut start = value[..anchor.start]
        .char_indices()
        .rev()
        .take((room - width) / 2)
        .last()
        .map_or(anchor.start, |(at, _)| at);
    let end = match value[start..].char_indices().nth(room) {
        Some((offset, _)) => start + offset,
        None => {
            start = value
                .char_indices()
                .rev()
                .nth(room - 1)
                .map_or(0, |(at, _)| at);
            value.len()
        }
    };
    let mut result = String::new();
    if markers && start != 0 {
        result.push_str(ELLIPSIS);
    }
    let match_start = result.len() + (anchor.start - start);
    result.push_str(&value[start..end]);
    if markers && end != value.len() {
        result.push_str(ELLIPSIS);
    }
    Clip {
        text: result,
        anchor: match_start..match_start + anchor.len(),
        source: start..end,
    }
}
