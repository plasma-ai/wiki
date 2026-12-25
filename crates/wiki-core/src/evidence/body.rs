//! Page search excerpts chosen from highlighted body lines.

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::ops::Range;

use wiki_pytext::text;

use crate::evidence::LineMap;
use crate::evidence::PageMeta;
use crate::evidence::Passage;
use crate::evidence::clip_around;
use crate::evidence::locate_highlighted_spans;
use crate::evidence::source::LineRange;
use crate::search::MAX_SNIPPET_TOKENS;
use crate::search::SearchOptions;

/// A long line can consume the token target by itself. Allow the first
/// two neighboring lines, then cap the displayed excerpt in characters.
const CONTEXT_LINES: usize = 2;
const CHARS_PER_TOKEN: usize = 16;
const MIN_EXCERPT_CHARS: usize = 320;

/// Selects disjoint sections or token windows in order of relevance.
pub(crate) fn extract_body_passages(
    map: &LineMap<'_>,
    body_offset: usize,
    highlighted_body: &str,
    (start, end): (&str, &str),
    max_passages: usize,
    options: &SearchOptions,
    meta: &PageMeta,
) -> Vec<Passage> {
    let Some(body_start) = map.line_index_for_decoded_offset(body_offset) else {
        return Vec::new();
    };
    // Exclude ineligible hits before ranking so they cannot displace a match.
    let page_date = meta.timestamp();
    let hits: Vec<_> = locate_highlighted_spans(highlighted_body, start, end)
        .into_iter()
        .filter_map(|(start, end)| {
            let span = body_offset + start..body_offset + end;
            let term = map.text.get(span.clone())?;
            let line = map.line_index_for_decoded_offset(span.start)?;
            options
                .time
                .matches(map.line_date(line, page_date))
                .then(|| BodyHit {
                    line,
                    span,
                    term: text::lower(term),
                })
        })
        .collect();

    let (windows, max_chars) = if options.section {
        // A time filter can separate a child section from its parent.
        let include_children = options.time.is_empty();
        let sections = hits
            .chunk_by(|a, b| map.same_section(a.line, b.line))
            .map(|group| map.section(group[0].line, body_start, include_children))
            .collect();
        (sections, None)
    } else {
        let tokens = options.snippet_tokens.clamp(1, MAX_SNIPPET_TOKENS) as usize;
        let max_chars = (tokens * CHARS_PER_TOKEN).max(MIN_EXCERPT_CHARS);
        (
            token_windows(map, &hits, body_start, tokens),
            Some(max_chars),
        )
    };
    let mut ranked: Vec<_> = windows
        .into_iter()
        .map(|lines| Candidate::score(map, &hits, lines))
        .collect();
    ranked.sort_by_key(|c| (Reverse(c.distinct_terms), Reverse(c.matches), c.lines.first));

    let mut chosen: Vec<Candidate> = Vec::new();
    for candidate in ranked {
        if chosen.len() == max_passages {
            break;
        }
        if !chosen.iter().any(|other| candidate.overlaps(other)) {
            chosen.push(candidate);
        }
    }
    chosen
        .into_iter()
        .map(|c| c.into_passage(map, meta, max_chars))
        .collect()
}

/// One highlight in the decoded page, in source order.
struct BodyHit {
    line: usize,
    span: Range<usize>,
    term: String,
}

struct Candidate {
    lines: LineRange,
    distinct_terms: usize,
    matches: usize,
    anchor: Range<usize>,
}

impl Candidate {
    fn score(map: &LineMap<'_>, hits: &[BodyHit], mut lines: LineRange) -> Self {
        let first = hits.partition_point(|hit| hit.line < lines.first);
        let end = hits.partition_point(|hit| hit.line <= lines.last);
        let matches = &hits[first..end];
        let terms: BTreeSet<_> = matches.iter().map(|hit| &hit.term).collect();

        // FTS5 highlights a phrase once even across line breaks. Include
        // the rest of the last match without crossing a heading boundary.
        let last = matches.last().expect("every window contains a hit");
        while let Some(next) = map.lines.get(lines.last + 1)
            && next.decoded_start < last.span.end
            && map.same_section(lines.last, lines.last + 1)
        {
            lines.last += 1;
        }
        Self {
            lines,
            distinct_terms: terms.len(),
            matches: matches.len(),
            anchor: matches[0].span.clone(),
        }
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.lines.first <= other.lines.last && self.lines.last >= other.lines.first
    }

    fn into_passage(self, map: &LineMap<'_>, meta: &PageMeta, max_chars: Option<usize>) -> Passage {
        let LineRange { first, last } = self.lines;
        let source = map.slice_lines(first, last);
        let base = map.lines[first].decoded_start;
        let anchor = self.anchor.start - base..(self.anchor.end - base).min(source.len());
        let (text, anchor) = if let Some(limit) = max_chars {
            let clip = clip_around(source, anchor, limit);
            (clip.text, clip.anchor)
        } else {
            (source.to_owned(), anchor)
        };
        Passage::from_body(
            map.span_for_lines(first, last),
            map.heading_for_line(first),
            meta,
            text,
            anchor,
            None,
        )
    }
}

/// Merges touching windows in the same section up to 1.5 times the token target.
fn token_windows(
    map: &LineMap<'_>,
    hits: &[BodyHit],
    body_start: usize,
    target: usize,
) -> Vec<LineRange> {
    let mut windows: Vec<_> = hits
        .chunk_by(|a, b| a.line == b.line)
        .map(|group| token_window(map, group[0].line, body_start, target))
        .collect();
    windows.sort_unstable();
    let merge_limit = target + target / 2;
    let mut merged: Vec<LineRange> = Vec::with_capacity(windows.len());
    for window in windows {
        if let Some(previous) = merged.last_mut()
            && window.first <= previous.last + 1
            && map.same_section(previous.first, window.first)
        {
            let last = previous.last.max(window.last);
            if text::split(map.slice_lines(previous.first, last)).count() <= merge_limit {
                previous.last = last;
                continue;
            }
        }
        merged.push(window);
    }
    merged
}

/// Grows one line per side, trying the preceding line first in each round.
fn token_window(map: &LineMap<'_>, anchor: usize, body_start: usize, target: usize) -> LineRange {
    let section = map.section(anchor, body_start, false);
    let mut first = anchor;
    let mut last = anchor;
    let count = |line| text::split(map.slice_lines(line, line)).count();
    let mut tokens = count(anchor);
    loop {
        let mut grew = false;
        if first > section.first {
            let extra = count(first - 1);
            if tokens + extra <= target || last - first < CONTEXT_LINES {
                first -= 1;
                tokens += extra;
                grew = true;
            }
        }
        if last < section.last {
            let extra = count(last + 1);
            if tokens + extra <= target || last - first < CONTEXT_LINES {
                last += 1;
                tokens += extra;
                grew = true;
            }
        }
        if !grew || tokens >= target {
            break;
        }
    }
    while first < anchor && map.is_blank(first) {
        first += 1;
    }
    while last > anchor && map.is_blank(last) {
        last -= 1;
    }
    LineRange { first, last }
}
