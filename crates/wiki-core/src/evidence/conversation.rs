//! Finds speaker turns and selects excerpts for a conversation query.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::btree_map::Entry;
use std::num::NonZeroUsize;

use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::evidence::HeadingRecord;
use crate::evidence::LineMap;
use crate::evidence::PageMeta;
use crate::evidence::Passage;
use crate::evidence::SourceSpan;
use crate::evidence::clip_around;

/// One parsed speaker turn inside a conversational Markdown document.
#[derive(Debug, Clone)]
struct ConversationTurn<'a> {
    /// Normalized role (`"user"`, `"assistant"`, or `"system"`).
    role: &'static str,
    /// The heading that begins this section, if any.
    heading: Option<&'a HeadingRecord>,
    /// Exact original-file span.
    span: SourceSpan,
    /// Full verbatim turn text.
    text: &'a str,
    /// Lowercase copy for lexical scoring.
    lower: String,
}

/// Options controlling focused conversational evidence reconstruction,
/// multi-window sentence clipping, and deterministic chronological outlines.
#[derive(Debug, Clone, Default)]
pub(crate) struct ConversationOptions<'a> {
    /// Pre-weighted `(lowercase_term, idf_weight)` query terms (when non-empty,
    /// overrides heuristic length/case weights).
    pub(crate) weighted_terms: &'a [(String, f64)],
    /// Rank-scored matched chunk spans `(byte_start, byte_end, norm_score)`.
    pub(crate) scored_spans: &'a [(u64, u64, f64)],
    /// Enable focused turn selection (token-boundary matching, IDF
    /// weights, rank-proportional chunk overlap, multi-window clipping).
    pub(crate) focused: bool,
    /// Boost turns/sentences carrying numeric/date/currency operands.
    pub(crate) prefer_operands: bool,
    /// Balance user/assistant budgets more evenly for historical assistant recall.
    pub(crate) prefer_assistant: bool,
    /// Reserve chronological outline buckets across the conversation for
    /// ordering/summarization queries.
    pub(crate) outline_buckets: usize,
    /// Explicit per-page limit on groups of adjacent turns.
    pub(crate) max_passages: Option<NonZeroUsize>,
}

/// Selects eligible speaker turns from a transcript and restores their
/// source order. A page with no conversation uses ordinary chunk passages.
pub(crate) fn build_conversation_passages(
    raw_bytes: &[u8],
    query_terms: &[String],
    meta: &PageMeta,
    max_chars: usize,
    opts: &ConversationOptions<'_>,
    eligible: impl Fn(Option<i64>) -> bool,
) -> Vec<Passage> {
    let Ok(line_map) = LineMap::from_raw_bytes(raw_bytes) else {
        return Vec::new();
    };
    let turns = parse_conversation_turns(&line_map, eligible);
    if turns.is_empty() || max_chars == 0 {
        return Vec::new();
    }
    let terms = if opts.weighted_terms.is_empty() {
        Cow::Owned(weight_query_terms(query_terms))
    } else {
        Cow::Borrowed(opts.weighted_terms)
    };
    let scores = score_turns(&turns, &terms, opts);
    let selected = select_turns(&turns, &scores, &terms, max_chars, opts);
    passages(&turns, selected, &scores, meta, opts.max_passages)
}

/// Without corpus frequencies, favor longer terms, names and numbers.
fn weight_query_terms(query_terms: &[String]) -> Vec<(String, f64)> {
    query_terms
        .iter()
        .filter(|term| term.len() >= 2)
        .map(|term| {
            let mut weight = if term.len() >= 6 { 1.5 } else { 1.0 };
            if term
                .bytes()
                .any(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
            {
                weight += 0.5;
            }
            (term.to_ascii_lowercase(), weight)
        })
        .collect()
}

struct Score {
    lexical: f64,
    total: f64,
    direct: bool,
}

/// Focused queries prefer a lexical match over a turn that merely shares
/// an indexed chunk with the evidence.
fn score_turns(
    turns: &[ConversationTurn<'_>],
    terms: &[(String, f64)],
    opts: &ConversationOptions<'_>,
) -> Vec<Score> {
    let mut scores = Vec::with_capacity(turns.len());
    for turn in turns {
        let lexical = terms
            .iter()
            .filter(|(term, _)| find_term(&turn.lower, term, opts.focused).is_some())
            .map(|(_, weight)| *weight)
            .sum::<f64>();
        let overlap = opts
            .scored_spans
            .iter()
            .filter(|&&(start, end, _)| turn.span.byte_start < end && turn.span.byte_end > start)
            .map(|&(_, _, score)| score)
            .fold(0.0, f64::max);
        let mut total = if !opts.focused {
            lexical + if overlap > 0.0 { 6.0 } else { 0.0 }
        } else if lexical > 0.0 {
            lexical + 2.5 * overlap
        } else {
            0.45 * overlap
        };
        if opts.focused && lexical > 0.0 {
            if opts.prefer_operands && has_numeric_or_date_operand(&turn.lower) {
                total += 0.75;
            }
            if opts.prefer_assistant && turn.role == "assistant" {
                total += 0.6;
            }
        }
        let direct = if opts.focused {
            lexical > 0.0
        } else {
            overlap > 0.0
        };
        scores.push(Score {
            lexical,
            total,
            direct,
        });
    }

    // A directly matched question and its reply are useful together.
    for i in 1..turns.len() {
        if turns[i - 1].heading != turns[i].heading {
            continue;
        }
        if scores[i].direct {
            scores[i - 1].total += if opts.focused { 1.2 } else { 2.0 };
        }
        if scores[i - 1].direct {
            let prefer_reply = opts.prefer_assistant && turns[i].role == "assistant";
            scores[i].total += if opts.focused && !prefer_reply {
                1.6
            } else {
                2.5
            };
        }
    }
    scores
}

/// Reserve the strongest match, then prefer whole user turns and their
/// replies. Source order is the tie-breaker and final presentation order.
fn select_turns(
    turns: &[ConversationTurn<'_>],
    scores: &[Score],
    terms: &[(String, f64)],
    budget: usize,
    opts: &ConversationOptions<'_>,
) -> BTreeMap<usize, String> {
    let mut selected = outline(turns, scores, terms, budget, opts);
    let mut used: usize = selected.values().map(|text| text.chars().count() + 1).sum();
    let mut order: Vec<_> = (0..turns.len()).collect();
    order.sort_by(|&a, &b| scores[b].total.total_cmp(&scores[a].total));
    let first = order[0];
    let any_positive = scores[first].total > 0.0;
    if any_positive && let Entry::Vacant(entry) = selected.entry(first) {
        let remaining = budget.saturating_sub(used);
        let source = turns[first].text;
        let cap = if source.chars().count() <= remaining {
            remaining
        } else {
            (remaining.saturating_mul(65) / 100).max(256).min(remaining)
        };
        let excerpt = clip_turn(source, terms, cap, opts);
        used += excerpt.chars().count() + 1;
        entry.insert(excerpt);
    }

    let user_pct = if opts.prefer_assistant { 55 } else { 70 };
    let user_budget = budget.saturating_mul(user_pct) / 100;
    for &i in &order {
        if scores[i].total <= 0.0 && (any_positive || !selected.is_empty()) {
            break;
        }
        if turns[i].role != "user" || selected.contains_key(&i) {
            continue;
        }
        let cost = turns[i].text.chars().count() + 1;
        if used + cost <= user_budget || (selected.is_empty() && cost <= budget) {
            selected.insert(i, turns[i].text.to_owned());
            used += cost;
        }
    }

    let paired_score = |i: usize, selected: &BTreeMap<usize, String>| {
        let paired = |j: usize| selected.contains_key(&j) && turns[i].heading == turns[j].heading;
        let adjacent = (i > 0 && paired(i - 1)) || paired(i + 1);
        scores[i].total + if adjacent { 1.5 } else { 0.0 }
    };
    order.retain(|i| !selected.contains_key(i));
    order.sort_by(|&a, &b| {
        paired_score(b, &selected)
            .total_cmp(&paired_score(a, &selected))
            .then(a.cmp(&b))
    });
    for &i in &order {
        if scores[i].total <= 0.0 && (any_positive || !selected.is_empty()) {
            continue;
        }
        let cost = turns[i].text.chars().count() + 1;
        if used + cost <= budget {
            selected.insert(i, turns[i].text.to_owned());
            used += cost;
        }
    }

    // Use spare room for one oversized turn, such as a long reply.
    let remaining = budget.saturating_sub(used);
    if (selected.is_empty() || remaining >= 256)
        && let Some(i) = order
            .into_iter()
            .filter(|i| !selected.contains_key(i))
            .max_by(|&a, &b| {
                paired_score(a, &selected)
                    .total_cmp(&paired_score(b, &selected))
                    .then(b.cmp(&a))
            })
        && (selected.is_empty() || paired_score(i, &selected) > 0.0)
    {
        selected.insert(i, clip_turn(turns[i].text, terms, remaining, opts));
    }
    selected
}

/// For chronology questions, spread part of the budget across the
/// transcript. Each bucket contributes a relevant, preferably new topic.
fn outline(
    turns: &[ConversationTurn<'_>],
    scores: &[Score],
    terms: &[(String, f64)],
    budget: usize,
    opts: &ConversationOptions<'_>,
) -> BTreeMap<usize, String> {
    let mut selected = BTreeMap::new();
    if opts.outline_buckets < 3 || turns.len() < 8 {
        return selected;
    }
    let buckets = opts.outline_buckets.min(turns.len() / 2).clamp(3, 12);
    let allowance = budget.saturating_mul(45) / 100;
    let per_bucket = (allowance / buckets).clamp(180, 480);
    let mut seen = BTreeSet::new();
    let mut used = 0;
    for bucket in 0..buckets {
        let start = bucket * turns.len() / buckets;
        let end = (bucket + 1) * turns.len() / buckets;
        let mut best = None;
        for i in start..end {
            let mut score = scores[i].lexical * 2.0
                + scores[i].total * 0.5
                + lexical_novelty(&turns[i].lower, &seen);
            if turns[i].role == "user" {
                score += 1.5;
            }
            if has_milestone_cue(&turns[i].lower) {
                score += 0.5;
            }
            if best.is_none_or(|(_, prev)| score > prev) {
                best = Some((i, score));
            }
        }
        let (i, _) = best.expect("each bucket spans at least two turns");
        let excerpt = clip_turn(turns[i].text, terms, per_bucket, opts);
        let cost = excerpt.chars().count() + 1;
        if used + cost <= allowance {
            seen.extend(novelty_tokens(&excerpt.to_ascii_lowercase()).map(str::to_owned));
            selected.insert(i, excerpt);
            used += cost;
        }
    }
    selected
}

/// Coalesces adjacent turns in reading order. A date boundary always
/// starts a new passage so dates and byte spans describe the same source.
fn passages(
    turns: &[ConversationTurn<'_>],
    selected: BTreeMap<usize, String>,
    scores: &[Score],
    meta: &PageMeta,
    limit: Option<NonZeroUsize>,
) -> Vec<Passage> {
    let mut groups: Vec<(f64, Passage)> = Vec::new();
    let mut previous = None;
    for (idx, text) in selected {
        let turn = &turns[idx];
        let heading = turn.heading;
        let heading_line = heading.map(|h| h.line_number);
        let adjacent = previous == idx.checked_sub(1);
        previous = Some(idx);
        if let Some((score, last)) = groups.last_mut()
            && adjacent
            && last.heading_line == heading_line
        {
            *score = score.max(scores[idx].total);
            last.text.push('\n');
            last.text.push_str(&text);
            last.span.line_end = turn.span.line_end;
            last.span.byte_end = turn.span.byte_end;
            if last.role.as_deref() != Some(turn.role) {
                last.role = Some("mixed".to_owned());
            }
            continue;
        }
        let (event_date, event_at) = heading.and_then(|h| h.date.as_ref()).map_or_else(
            || (meta.event_date.clone(), meta.event_at),
            |(date, time)| (Some(date.clone()), Some(*time)),
        );
        let passage = Passage {
            span: turn.span,
            heading: heading.map(|h| h.text.clone()),
            heading_line,
            event_date,
            event_at,
            text,
            match_field: None,
            role: Some(turn.role.to_owned()),
            resolved_dates: Vec::new(),
        };
        groups.push((scores[idx].total, passage));
    }

    // Rank a group by its strongest turn so longer conversations do
    // not displace a single relevant answer. Ties favor earlier turns.
    if let Some(limit) = limit
        && groups.len() > limit.get()
    {
        groups.sort_by(|a, b| b.0.total_cmp(&a.0));
        groups.truncate(limit.get());
        groups.sort_unstable_by_key(|(_, passage)| passage.span.line_start);
    }
    groups.into_iter().map(|(_, passage)| passage).collect()
}

/// Prefer explicit role markers to named speakers so labels in an answer
/// such as "Pros:" or "Example:" cannot split a turn.
fn parse_conversation_turns<'a>(
    map: &'a LineMap<'_>,
    eligible: impl Fn(Option<i64>) -> bool,
) -> Vec<ConversationTurn<'a>> {
    let mut starts = Vec::new();
    let mut names = Vec::new();
    let mut speakers = BTreeSet::new();
    let mut repeated = false;
    for (i, line) in map.lines.iter().enumerate() {
        if !line.prose {
            continue;
        }
        let source = map.slice_lines(i, i);
        if let Some(role) = detect_standard_turn_role(source) {
            starts.push((i, role));
        } else if let Some(name) = detect_named_speaker(source) {
            repeated |= !speakers.insert(name);
            names.push((i, "user"));
        }
    }
    if starts.len() < 2 {
        if !repeated {
            return Vec::new();
        }
        starts = names;
    }

    let mut turns = Vec::new();
    for (i, &(start, role)) in starts.iter().enumerate() {
        let heading = map.heading_for_line(start);
        let timestamp = heading.and_then(|h| h.date.as_ref().map(|(_, time)| *time));
        if !eligible(timestamp) {
            continue;
        }
        // The next header can start an excluded session before its first
        // speaker marker. Stop at the header even if no marker follows it.
        let (_, section_end) = map.section_bounds(start, 0, false);
        let mut end = starts
            .get(i + 1)
            .map_or(section_end, |&(next, _)| section_end.min(next - 1));
        while end > start && text::strip(map.slice_lines(end, end)).is_empty() {
            end -= 1;
        }
        let text = map.slice_lines(start, end);
        turns.push(ConversationTurn {
            role,
            heading,
            span: map.span_for_lines(start, end),
            text,
            lower: text.to_ascii_lowercase(),
        });
    }
    turns
}

/// Detects an explicit column-0 standard role marker (`user:`, `human:`,
/// `assistant:`, `ai:`, `bot:`, `system:`) followed by end-of-line or space.
fn detect_standard_turn_role(line: &str) -> Option<&'static str> {
    if line.is_empty() || line.starts_with([' ', '\t', '#', '-']) {
        return None;
    }
    let colon = line.find(':')?;
    if colon == 0 || colon > 16 {
        return None;
    }
    let after = &line[colon + 1..];
    if !after.is_empty() && !after.starts_with(' ') {
        return None;
    }
    let label = text::strip(&line[..colon]).to_ascii_lowercase();
    match label.as_str() {
        "user" | "human" => Some("user"),
        "assistant" | "ai" | "bot" => Some("assistant"),
        "system" => Some("system"),
        _ => None,
    }
}

/// Detects a column-0 capitalized named speaker (`Alice: ...`, `Sarah Garcia: ...`)
/// while excluding common prose/metadata labels.
fn detect_named_speaker(line: &str) -> Option<String> {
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
    if line.is_empty() || line.starts_with([' ', '\t', '#', '-']) {
        return None;
    }
    let colon = line.find(':')?;
    if colon == 0 || colon > 32 {
        return None;
    }
    if !line[colon + 1..].starts_with(' ') {
        return None;
    }
    let label = text::strip(&line[..colon]);
    let words: Vec<&str> = text::split(label).collect();
    if words.is_empty() || words.len() > 3 {
        return None;
    }
    let low = label.to_ascii_lowercase();
    if EXCLUDED.contains(&low.as_str()) {
        return None;
    }
    if words.iter().all(|w| {
        let mut chars = w.chars();
        chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && chars.all(|c| unicode::ALPHA.contains(c) || c == '-')
    }) {
        return Some(low);
    }
    None
}

/// Select one sentence window, or up to three with distinct query evidence
/// in focused mode. Grow the windows evenly, keeping the speaker label.
fn clip_turn(
    source: &str,
    terms: &[(String, f64)],
    max_chars: usize,
    opts: &ConversationOptions<'_>,
) -> String {
    if source.chars().nth(max_chars).is_none() {
        return source.to_owned();
    }
    let (prefix, body) = match source.find(": ") {
        Some(pos) if pos <= 32 => source.split_at(pos + 2),
        _ => ("", source),
    };
    // Reserve room for a leading and a trailing ellipsis.
    let budget = max_chars.saturating_sub(prefix.chars().count() + 8);
    if budget == 0 || text::strip(body).is_empty() {
        return clip_around(source, 0, max_chars);
    }
    let sentences: Vec<_> = body
        .split_inclusive(['.', '!', '?', '\n'])
        .map(text::strip)
        .filter(|sentence| !sentence.is_empty())
        .map(|sentence| {
            let lower = sentence.to_ascii_lowercase();
            let matched = terms
                .iter()
                .enumerate()
                .filter_map(|(i, (term, _))| {
                    find_term(&lower, term, opts.focused).map(|pos| (i, pos))
                })
                .collect();
            Sentence {
                text: sentence,
                chars: sentence.chars().count(),
                matched,
                operand: opts.prefer_operands && has_numeric_or_date_operand(&lower),
            }
        })
        .collect();
    let selected = select_sentences(&sentences, terms, budget, opts.focused);
    if selected.len() == 1 {
        let sentence = &sentences[*selected.first().expect("one selected sentence")];
        if sentence.chars > budget {
            let anchor = sentence
                .matched
                .iter()
                .max_by(|&&(a, _), &&(b, _)| terms[a].1.total_cmp(&terms[b].1))
                .map_or(0, |&(_, pos)| pos);
            return format!("{prefix}{}", clip_around(sentence.text, anchor, budget));
        }
    }
    let mut output = String::from(prefix);
    let mut next = 0;
    for i in selected {
        if next > 0 {
            output.push(' ');
        }
        if i > next {
            output.push_str("... ");
        }
        output.push_str(sentences[i].text);
        next = i + 1;
    }
    if next < sentences.len() {
        output.push_str(" ...");
    }
    output
}

struct Sentence<'a> {
    text: &'a str,
    chars: usize,
    matched: Vec<(usize, usize)>,
    operand: bool,
}

/// Choose the strongest sentence first. Each further sentence must fit and
/// gains the most from terms the excerpt does not yet include.
fn select_sentences(
    sentences: &[Sentence<'_>],
    terms: &[(String, f64)],
    budget: usize,
    focused: bool,
) -> BTreeSet<usize> {
    let mut covered = vec![false; terms.len()];
    let mut selected = BTreeSet::new();
    let mut windows = Vec::new();
    let mut used = 0;
    for _ in 0..if focused { 3 } else { 1 } {
        let mut best = None;
        for (i, sentence) in sentences.iter().enumerate() {
            if !selected.is_empty()
                && (used + sentence.chars + 5 > budget
                    || selected.range(i.saturating_sub(1)..=i + 1).next().is_some())
            {
                continue;
            }
            let mut gain = 0.0;
            for &(term, _) in &sentence.matched {
                gain += terms[term].1 * if covered[term] { 0.2 } else { 1.0 };
            }
            if sentence.operand && (!sentence.matched.is_empty() || !selected.is_empty()) {
                gain += 1.25;
            }
            if (gain > 0.0 || selected.is_empty()) && best.is_none_or(|(_, prev)| gain > prev) {
                best = Some((i, gain));
            }
        }
        let Some((i, _)) = best else {
            break;
        };
        for &(term, _) in &sentences[i].matched {
            covered[term] = true;
        }
        used += sentences[i].chars + if selected.is_empty() { 0 } else { 5 };
        selected.insert(i);
        windows.push((i, i));
    }

    // Grow each window one sentence per side, counting overlaps just once.
    loop {
        let mut grew = false;
        for (left, right) in &mut windows {
            if *left > 0 && used + sentences[*left - 1].chars < budget && selected.insert(*left - 1)
            {
                *left -= 1;
                used += sentences[*left].chars + 1;
                grew = true;
            }
            if *right + 1 < sentences.len()
                && used + sentences[*right + 1].chars < budget
                && selected.insert(*right + 1)
            {
                *right += 1;
                used += sentences[*right].chars + 1;
                grew = true;
            }
        }
        if !grew {
            return selected;
        }
    }
}

/// Match whole words, including simple English inflections for long
/// terms. Both inputs use ASCII lowercase, preserving byte offsets.
pub(crate) fn contains_term_boundary(lower: &str, term: &str) -> bool {
    find_term(lower, term, true).is_some()
}

fn find_term(lower: &str, term: &str, focused: bool) -> Option<usize> {
    if term.is_empty() {
        return None;
    }
    if !focused {
        return lower.find(term);
    }
    const SUFFIXES: [&str; 7] = ["ing", "es", "ed", "er", "ly", "s", "d"];
    let long = |word: &str| word.chars().nth(4).is_some();
    let boundary = |tail: &str| {
        tail.chars()
            .next()
            .is_none_or(|c| !unicode::ALNUM.contains(c))
    };
    let find = |word: &str| {
        lower.match_indices(word).find_map(|(i, _)| {
            if lower[..i]
                .chars()
                .next_back()
                .is_some_and(|c| unicode::ALNUM.contains(c))
            {
                return None;
            }
            let tail = &lower[i + word.len()..];
            let ends_word = boundary(tail)
                || (long(word)
                    && SUFFIXES
                        .iter()
                        .any(|suffix| tail.strip_prefix(suffix).is_some_and(boundary)));
            ends_word.then_some(i)
        })
    };
    find(term).or_else(|| {
        SUFFIXES
            .iter()
            .filter_map(|suffix| term.strip_suffix(suffix))
            .filter(|stem| long(stem))
            .find_map(find)
    })
}

/// Returns whether `lower` contains a numeric quantity, currency amount,
/// percentage, or 4-digit year useful for quantitative/temporal queries.
fn has_numeric_or_date_operand(lower: &str) -> bool {
    lower.bytes().any(|b| b.is_ascii_digit())
}

/// Returns whether `lower` contains a topical transition or milestone cue
/// helpful when building deterministic chronological outlines.
fn has_milestone_cue(lower: &str) -> bool {
    const CUES: &[&str] = &[
        "started",
        "starting",
        "finished",
        "completed",
        "decided",
        "moved",
        "set up",
        "setting up",
        "implemented",
        "implementing",
        "added",
        "adding",
        "switched",
        "updated",
        "planned",
        "launched",
        "visited",
        "bought",
        "first ",
        "next ",
        "finally",
    ];
    CUES.iter().any(|cue| lower.contains(cue))
}

/// Measures how many content words are new to the outline.
fn lexical_novelty(lower: &str, seen: &BTreeSet<String>) -> f64 {
    let mut total = 0.0;
    let mut novel = 0.0;
    for token in novelty_tokens(lower) {
        total += 1.0;
        if !seen.contains(token) {
            novel += 1.0;
        }
    }
    if total == 0.0 {
        0.0
    } else {
        1.2 * novel / total
    }
}

fn novelty_tokens(lower: &str) -> impl Iterator<Item = &str> {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| token.len() >= 5)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use super::ConversationOptions;
    use super::build_conversation_passages;
    use super::contains_term_boundary;
    use crate::evidence::PageMeta;
    use crate::temporal::parse_bound;

    /// Checks that an undated subheading inherits its session date and
    /// apparent headings or speakers inside a code block stay in the turn.
    #[test]
    fn a_turn_ends_at_the_next_session() {
        let source = "## [2024-03-10] Visit\r\n### Notes\r\n\
            user: The ferry booking is saved here.\r\n\
            ~~~\r\n## [2025-06-07]\r\nassistant: example\r\n~~~\r\n\
            ## [2024-03-12] Return\r\nuser: The ferry was late.\r\n";
        let before = parse_bound("2024-03-12").expect("valid cutoff");
        let passages = build_conversation_passages(
            source.as_bytes(),
            &["ferry".to_owned()],
            &PageMeta::default(),
            source.len(),
            &ConversationOptions::default(),
            |date| date.is_some_and(|time| time < before),
        );
        assert_eq!(passages.len(), 1);
        let turn = &passages[0];
        assert_eq!(turn.role.as_deref(), Some("user"));
        assert_eq!(turn.heading.as_deref(), Some("### Notes"));
        assert_eq!(turn.event_date.as_deref(), Some("2024-03-10"));
        assert_eq!(turn.span.line_end, 7);
        assert!(turn.text.ends_with("assistant: example\n~~~"));
    }

    /// Checks that a limit keeps whole exchanges and their source order,
    /// even when the strongest match is at the end of the transcript.
    #[test]
    fn a_passage_limit_prioritizes_the_best_exchange() {
        let source = b"# Plan\nuser: Take the ferry.\n\
            # Booking\nuser: Where is the ferry ticket?\nassistant: In your inbox.\n\
            # Departure\nuser: Is the ferry schedule on the ticket?\nassistant: Yes.\n";
        let terms = ["ferry", "schedule", "ticket"].map(str::to_owned);
        for (count, expected) in [
            (1, &["# Departure"][..]),
            (2, &["# Booking", "# Departure"][..]),
        ] {
            let options = ConversationOptions {
                scored_spans: &[(0, source.len() as u64, 1.0)],
                max_passages: NonZeroUsize::new(count),
                ..ConversationOptions::default()
            };
            let passages = build_conversation_passages(
                source,
                &terms,
                &PageMeta::default(),
                source.len(),
                &options,
                |_| true,
            );
            let headings: Vec<_> = passages
                .iter()
                .filter_map(|p| p.heading.as_deref())
                .collect();
            assert_eq!(headings, expected);
            assert!(passages.iter().all(|p| p.role.as_deref() == Some("mixed")));
        }
    }

    /// Checks that inflections match but a prefix of a longer word does not.
    #[test]
    fn focused_terms_match_whole_words() {
        for (word, term, expected) in [
            ("career", "car", false),
            ("café", "caf", false),
            ("my car", "car", true),
            ("gardening", "garden", true),
            ("garden", "gardening", true),
        ] {
            assert_eq!(
                contains_term_boundary(word, term),
                expected,
                "{word}, {term}"
            );
        }
    }
}
