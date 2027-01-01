//! Speaker labels, turn boundaries and indexed matches in a transcript.

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::ops::Range;

use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::evidence::HeadingRecord;
use crate::evidence::LineMap;
use crate::evidence::SourceSpan;
use crate::evidence::conversation::ConversationEvidence;
use crate::evidence::conversation::ConversationOptions;
use crate::evidence::conversation::ConversationTerm;
use crate::evidence::conversation::Role;
use crate::evidence::conversation::Score;
use crate::evidence::conversation::Turn;
use crate::evidence::match_anchor;

/// Finds turns before filtering so excluded turns still separate exchanges.
pub(super) fn parse<'a>(
    map: &'a LineMap<'_>,
    eligible: impl Fn(Option<i64>) -> bool,
) -> Vec<Turn<'a>> {
    let starts = speaker_lines(map);
    let mut turns = Vec::new();
    for (ordinal, &(first, role)) in starts.iter().enumerate() {
        let heading = map.heading_for_line(first);
        if !eligible(heading.and_then(HeadingRecord::timestamp)) {
            continue;
        }
        // A new session can start before its first speaker marker.
        let section_end = map.section(first, 0, false).last;
        let mut last = starts
            .get(ordinal + 1)
            .map_or(section_end, |&(next, _)| section_end.min(next - 1));
        while last > first && map.is_blank(last) {
            last -= 1;
        }
        let text = map.slice_lines(first, last);
        turns.push(Turn {
            ordinal,
            role,
            heading,
            span: map.span_for_lines(first, last),
            text,
            anchor: 0..0,
            offset: map.lines[first].decoded_start,
            lower: OnceCell::new(),
            chars: OnceCell::new(),
            score: Score::default(),
        });
    }
    turns
}

/// Prefers explicit roles so labels inside an answer cannot split it.
fn speaker_lines(map: &LineMap<'_>) -> Vec<(usize, Role)> {
    // Test the original label width in bytes, including any trailing spaces.
    const MAX_ROLE_BYTES: usize = 16;
    const MAX_NAME_BYTES: usize = 32;

    let mut starts = Vec::new();
    let mut names = Vec::new();
    let mut speakers = BTreeSet::new();
    for (i, line) in map.lines.iter().enumerate() {
        if !line.prose {
            continue;
        }
        let source = map.slice_lines(i, i);
        if source.starts_with([' ', '\t', '#', '-']) {
            continue;
        }
        let Some((raw, after)) = source.split_once(':') else {
            continue;
        };
        if raw.is_empty()
            || raw.len() > MAX_NAME_BYTES
            || !(after.is_empty() || after.starts_with(' '))
        {
            continue;
        }
        let label = text::strip(raw);
        let lower = label.to_ascii_lowercase();
        if raw.len() <= MAX_ROLE_BYTES
            && let Some(role) = Role::parse(&lower)
        {
            starts.push((i, role));
        } else if !after.is_empty() && is_name(label, &lower) {
            speakers.insert(lower);
            names.push((i, Role::User));
        }
    }

    // Two explicit markers establish a dialogue. Also accept a repeated
    // name if the only explicit markers are replies to that named user.
    let explicit = starts.len() >= 2;
    let repeated = speakers.len() < names.len();
    let named_user = speakers.len() == 1
        && starts
            .iter()
            .all(|&(i, role)| role == Role::Assistant && names[0].0 < i);
    if repeated && (!explicit || named_user) {
        starts.extend(names);
        starts.sort_unstable_by_key(|&(i, _)| i);
    } else if !explicit {
        return Vec::new();
    }
    starts
}

/// A speaker name can have up to three capitalized words. Ignore common
/// prose and metadata labels even when capitalized.
fn is_name(label: &str, lower: &str) -> bool {
    const MAX_WORDS: usize = 3;
    const EXCLUDED: &[&str] = &[
        "session timestamp",
        "timestamp",
        "date",
        "time",
        "note",
        "summary",
        "warning",
        "tip",
        "example",
        "pros",
        "cons",
        "step",
        "title",
        "desc",
        "author",
        "source",
        "status",
        "result",
        "answer",
        "question",
        "context",
        "http",
        "https",
    ];
    if label.is_empty() || EXCLUDED.contains(&lower) {
        return false;
    }
    text::split(label).enumerate().all(|(index, word)| {
        let mut chars = word.chars();
        index < MAX_WORDS
            && chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && chars.all(|c| unicode::ALPHA.contains(c) || c == '-')
    })
}

/// Returns whether every highlight belongs to a turn. Only then may the
/// dialogue replace the indexed passage. Earlier anchors still guide any
/// supplemental excerpts if a later highlight falls outside the dialogue.
pub(super) fn anchor(
    map: &LineMap<'_>,
    turns: &mut [Turn<'_>],
    evidence: &ConversationEvidence<'_>,
    options: &ConversationOptions<'_>,
) -> bool {
    let Some(base) = map.decoded_offset(evidence.chunk_start) else {
        return false;
    };
    let mut remaining = evidence.matches;
    for turn in turns {
        let end = turn.offset + turn.text.len();
        let count = remaining.partition_point(|&(_, stop)| base + stop <= end);
        let (matches, rest) = remaining.split_at(count);
        let Some(&(first, _)) = matches.first() else {
            continue;
        };
        if base + first < turn.offset {
            return false;
        }
        let hit = turn_anchor(&map.text[base..], base, matches, options);
        turn.anchor = base + hit.start - turn.offset..base + hit.end - turn.offset;
        remaining = rest;
    }
    !evidence.matches.is_empty() && remaining.is_empty()
}

/// Prefer stronger query words when the highlights have comparable
/// weights. Keep the local anchor on ties and for compound identifiers
/// whose individual words were scored separately.
fn turn_anchor(
    text: &str,
    base: usize,
    matches: &[(usize, usize)],
    options: &ConversationOptions<'_>,
) -> Range<usize> {
    let mut hit = match_anchor(text, matches);
    if !options.focused || matches.len() == 1 {
        return hit;
    }
    let weight = |start: usize, end: usize| {
        let span = (base + start, base + end);
        options
            .weighted_terms
            .iter()
            .filter_map(|(term, weight)| {
                let ConversationTerm::Indexed(spans) = term else {
                    return None;
                };
                spans.binary_search(&span).ok().map(|_| *weight)
            })
            .max_by(f64::total_cmp)
    };
    let Some(mut best) = weight(hit.start, hit.end) else {
        return hit;
    };
    for &(start, end) in matches {
        if let Some(score) = weight(start, end)
            && score > best
        {
            best = score;
            hit = start..end;
        }
    }
    hit
}

/// Finds gaps where a second indexed passage can add non-dialogue evidence.
pub(super) fn prose_spans(map: &LineMap<'_>, turns: &[Turn<'_>]) -> Vec<SourceSpan> {
    let mut spans = Vec::new();
    let mut start = 0;
    for turn in turns {
        // Convert the one-based, inclusive span to zero-based slice boundaries.
        let mut end = turn.span.line_start - 1;
        while end > start && map.is_blank(end - 1) {
            end -= 1;
        }
        if start < end {
            spans.push(map.span_for_lines(start, end - 1));
        }
        start = turn.span.line_end;
    }
    if start < map.lines.len() {
        spans.push(map.span_for_lines(start, map.lines.len() - 1));
    }
    spans
}
