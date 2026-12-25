//! Finds speaker turns and selects excerpts for a conversation query.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::ops::Range;

use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::evidence::HeadingRecord;
use crate::evidence::LineMap;
use crate::evidence::PageMeta;
use crate::evidence::Passage;
use crate::evidence::SourceSpan;
use crate::evidence::clip_around;
use crate::evidence::match_anchor;
use crate::search::SearchError;
use crate::temporal::resolve_relative_dates;

/// A focused reply or outline entry shares the page with other evidence.
const CONTEXT_CHARS: usize = 480;

/// Room for a leading and a trailing ellipsis with their spaces.
const ELLIPSES: usize = 8;

/// One parsed speaker turn inside a conversational Markdown document.
#[derive(Debug, Clone)]
struct ConversationTurn<'a> {
    /// Position before removing excluded or overlapping turns.
    ordinal: usize,
    /// Normalized role (`"user"`, `"assistant"`, or `"system"`).
    role: &'static str,
    /// The heading that begins this section, if any.
    heading: Option<&'a HeadingRecord>,
    /// Exact original-file span.
    span: SourceSpan,
    /// Full verbatim turn text.
    text: &'a str,
    /// Highlight from the top-ranked chunk, relative to this turn.
    anchor: Range<usize>,
    /// Start in the decoded page, for looking up indexed word positions.
    offset: usize,
    /// Lowercase copy for lexical scoring.
    lower: String,
}

/// A selected turn and the match that survived clipping, if any.
struct Excerpt {
    text: String,
    anchor: Range<usize>,
    /// Verbatim byte ranges in the turn, empty for a whole turn.
    windows: Vec<Range<usize>>,
}

impl ConversationTurn<'_> {
    fn follows(&self, previous: &Self) -> bool {
        self.ordinal == previous.ordinal + 1 && self.heading == previous.heading
    }

    fn overlaps(&self, span: &SourceSpan) -> bool {
        self.span.byte_start < span.byte_end && self.span.byte_end > span.byte_start
    }

    /// Preserve the complete indexed word whenever the caller's limit permits.
    fn excerpt_limit(&self, budget: usize, cap: usize) -> usize {
        let matched = self.text[self.anchor.clone()].chars().count();
        budget.min(cap.max(matched))
    }

    /// The speaker can occupy a line of its own.
    fn speaker(&self) -> &str {
        let colon = self.text.find(':').expect("every turn has a speaker");
        &self.text[..(colon + 2).min(self.text.len())]
    }

    fn whole(&self) -> Excerpt {
        Excerpt {
            text: self.text.to_owned(),
            anchor: self.anchor.clone(),
            windows: Vec::new(),
        }
    }
}

/// Source locations for a single page. The tokenizer reports matches
/// relative to the decoded chunk, while chunk offsets are raw file bytes.
pub(crate) struct ConversationEvidence<'a> {
    pub(crate) query_terms: &'a [String],
    pub(crate) chunk_start: u64,
    pub(crate) matches: &'a [(usize, usize)],
    /// Ranked chunks, as (start, end, relevance).
    pub(crate) scored_spans: &'a [(u64, u64, f64)],
}

/// Ordinary conversation search scores literal substrings. Corpus-weighted
/// searches use token positions in the decoded page.
#[derive(Debug, Clone)]
pub(crate) enum ConversationTerm {
    Literal(String),
    Indexed(Vec<(usize, usize)>),
}

impl ConversationTerm {
    fn find(&self, lower: &str, offset: usize) -> Option<usize> {
        match self {
            Self::Literal(term) => lower.find(term),
            Self::Indexed(spans) => {
                let first = spans.partition_point(|&(start, _)| start < offset);
                let &(start, end) = spans.get(first)?;
                (end <= offset + lower.len()).then_some(start - offset)
            }
        }
    }
}

/// Options controlling focused conversational evidence reconstruction,
/// multi-window sentence clipping, and deterministic chronological outlines.
#[derive(Debug, Clone, Default)]
pub(crate) struct ConversationOptions<'a> {
    /// Pre-weighted `(term, idf_weight)` query terms (when non-empty,
    /// overrides heuristic length/case weights).
    pub(crate) weighted_terms: &'a [(ConversationTerm, f64)],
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
    /// Resolve dates against the unclipped speaker turns.
    pub(crate) resolve_dates: bool,
    /// Explicit per-page limit on groups of adjacent turns.
    pub(crate) max_passages: Option<NonZeroUsize>,
}

/// Selects eligible turns around a match. An indexed passage outside
/// the dialogue keeps its own attribution and uses the same page budget.
pub(crate) fn build_conversation_passages(
    line_map: &LineMap<'_>,
    evidence: &ConversationEvidence<'_>,
    indexed: impl FnOnce(Option<(usize, &[SourceSpan])>) -> Result<Vec<Passage>, SearchError>,
    meta: &PageMeta,
    max_chars: usize,
    opts: &ConversationOptions<'_>,
    eligible: impl Fn(Option<i64>) -> bool,
) -> Result<Vec<Passage>, SearchError> {
    let mut turns = parse_conversation_turns(line_map, eligible);
    if turns.is_empty() || max_chars == 0 {
        return indexed(None);
    }

    let limit = opts.max_passages.map_or(usize::MAX, NonZeroUsize::get);
    let remaining = |passages: &[Passage]| {
        // Reserve a separator before each additional excerpt.
        passages.iter().fold(max_chars, |budget, passage| {
            budget.saturating_sub(passage.text.chars().count() + 1)
        })
    };
    let dialogue = |turns: &[ConversationTurn<'_>], budget| {
        let terms = if opts.weighted_terms.is_empty() {
            Cow::Owned(weight_query_terms(evidence.query_terms))
        } else {
            Cow::Borrowed(opts.weighted_terms)
        };
        let scores = score_turns(turns, &terms, evidence, opts);
        let selected = select_turns(turns, &scores, &terms, budget, max_chars, opts);
        passages(turns, selected, &scores, meta, opts)
    };

    if anchor_turns(line_map, &mut turns, evidence) {
        let mut result = dialogue(&turns, max_chars);
        result.truncate(limit);
        if !opts.focused || result.len() == limit || evidence.scored_spans.len() == 1 {
            return Ok(result);
        }

        // Exclude dialogue before the index spends space on another passage.
        let budget = remaining(&result);
        if budget > 0 {
            let mut prose = Vec::new();
            let mut start = 0;
            for turn in &turns {
                let mut end = turn.span.line_start - 1;
                while end > start && text::strip(line_map.slice_lines(end - 1, end - 1)).is_empty()
                {
                    end -= 1;
                }
                if start < end {
                    prose.push(line_map.span_for_lines(start, end - 1));
                }
                start = turn.span.line_end;
            }
            if start < line_map.lines.len() {
                prose.push(line_map.span_for_lines(start, line_map.lines.len() - 1));
            }
            result.extend(indexed(Some((budget, &prose)))?);
            result.truncate(limit);
        }
        return Ok(result);
    }

    // A heading or introduction supplied part of the match. Reserve the
    // indexed passages first and never quote their contents twice.
    let mut result = indexed(None)?;
    if !opts.focused || result.len() >= limit {
        return Ok(result);
    }
    let budget = remaining(&result);
    if budget > 0 {
        turns.retain(|turn| !result.iter().any(|passage| turn.overlaps(&passage.span)));
        result.extend(dialogue(&turns, budget));
        result.truncate(limit);
    }
    Ok(result)
}

/// Without corpus frequencies, favor longer terms, names and numbers.
fn weight_query_terms(query_terms: &[String]) -> Vec<(ConversationTerm, f64)> {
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
            (ConversationTerm::Literal(term.to_ascii_lowercase()), weight)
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
    terms: &[(ConversationTerm, f64)],
    evidence: &ConversationEvidence<'_>,
    opts: &ConversationOptions<'_>,
) -> Vec<Score> {
    let mut scores = Vec::with_capacity(turns.len());
    for turn in turns {
        let lexical = terms
            .iter()
            .filter(|(term, _)| term.find(&turn.lower, turn.offset).is_some())
            .map(|(_, weight)| *weight)
            .sum::<f64>();
        let overlap = evidence
            .scored_spans
            .iter()
            .filter(|&&(start, end, _)| turn.span.byte_start < end && turn.span.byte_end > start)
            .map(|&(_, _, score)| score)
            .fold(0.0, f64::max);
        let mut total = if !opts.focused {
            lexical + if overlap > 0.0 { 6.0 } else { 0.0 }
        } else if lexical > 0.0 {
            lexical + 2.5 * overlap
        } else if opts.prefer_operands || opts.outline_buckets > 0 {
            // A date, count or milestone can appear without the topic words.
            0.45 * overlap
        } else {
            0.0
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
            // The index can match a question even when every word was
            // filtered out of the terms used to rank individual turns.
            lexical > 0.0 || (terms.is_empty() && !turn.anchor.is_empty())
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
        if !turns[i].follows(&turns[i - 1]) {
            continue;
        }
        if scores[i].direct {
            // Favor the question that prompted a matching reply over
            // an equally close follow-up on a different topic.
            let question = turns[i - 1].role == "user" && turns[i].role == "assistant";
            scores[i - 1].total += if opts.focused && !question { 1.2 } else { 2.0 };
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

/// Charge one separator per turn except the first.
fn turns_fit<'a>(turns: impl Iterator<Item = &'a ConversationTurn<'a>>, budget: usize) -> bool {
    let mut remaining = budget + 1;
    for turn in turns {
        let cost = turn.text.chars().count() + 1;
        if cost > remaining {
            return false;
        }
        remaining -= cost;
    }
    true
}

/// Reserve the strongest match, then prefer whole user turns and their
/// replies. Source order is the tie-breaker and final presentation order.
fn select_turns(
    turns: &[ConversationTurn<'_>],
    scores: &[Score],
    terms: &[(ConversationTerm, f64)],
    budget: usize,
    page_budget: usize,
    opts: &ConversationOptions<'_>,
) -> BTreeMap<usize, Excerpt> {
    // A turn that merely shares a chunk with a match is context. Reserve
    // the strongest actual match before allocating room to the outline.
    let mut order: Vec<_> = (0..turns.len()).collect();
    order.sort_by(|&a, &b| {
        turns[a]
            .anchor
            .is_empty()
            .cmp(&turns[b].anchor.is_empty())
            .then_with(|| scores[b].total.total_cmp(&scores[a].total))
    });
    let Some(first) = order
        .iter()
        .copied()
        .find(|&i| !turns[i].anchor.is_empty() || scores[i].direct)
    else {
        return BTreeMap::new();
    };
    // An outline needs samples only when the eligible conversation is too long.
    if opts.outline_buckets > 0 && turns_fit(turns.iter(), budget) {
        return turns
            .iter()
            .enumerate()
            .map(|(i, turn)| (i, turn.whole()))
            .collect();
    }

    // Prefer whole replies when the relevant exchanges fit or the query asks
    // for a recommendation. Otherwise leave room for user statements and events.
    let relevant = turns
        .iter()
        .zip(scores)
        .filter_map(|(turn, score)| (score.direct || score.total > 0.0).then_some(turn));
    let reply_budget = if !opts.focused
        || opts.prefer_assistant
        || (opts.outline_buckets == 0 && turns_fit(relevant, budget))
    {
        usize::MAX
    } else {
        (budget.saturating_mul(30) / 100).max(CONTEXT_CHARS)
    };
    let turn = &turns[first];
    let len = turn.text.chars().count();
    let cap = if turn.role == "assistant" && len > reply_budget {
        reply_budget
    } else if len <= budget {
        budget
    } else {
        (budget.saturating_mul(65) / 100).max(256)
    };
    let excerpt = clip_turn(turn, terms, turn.excerpt_limit(budget, cap), opts);
    // Each additional turn needs one separator before its text.
    let mut used = excerpt.text.chars().count();
    let mut selected = BTreeMap::from([(first, excerpt)]);
    let allowance = (page_budget.saturating_mul(45) / 100).min(budget - used);
    for (i, excerpt) in outline(turns, scores, terms, first, allowance, opts) {
        used += excerpt.text.chars().count() + 1;
        selected.insert(i, excerpt);
    }

    // User statements can fill the outline. Otherwise leave space for replies.
    let user_budget = if opts.prefer_assistant {
        budget.saturating_mul(55) / 100
    } else if selected.len() > 1 {
        budget
    } else {
        budget.saturating_mul(70) / 100
    };
    for &i in &order {
        if scores[i].total <= 0.0 {
            continue;
        }
        if turns[i].role != "user" || selected.contains_key(&i) {
            continue;
        }
        let cost = turns[i].text.chars().count() + 1;
        if used + cost <= user_budget {
            selected.insert(i, turns[i].whole());
            used += cost;
        }
    }

    add_context(
        turns,
        scores,
        terms,
        budget - used,
        reply_budget,
        opts,
        &mut selected,
    );
    selected
}

/// Complete exchanges before clipping another oversized turn. In focused
/// mode, a shared chunk alone does not justify starting a new exchange.
fn add_context(
    turns: &[ConversationTurn<'_>],
    scores: &[Score],
    terms: &[(ConversationTerm, f64)],
    mut remaining: usize,
    reply_budget: usize,
    opts: &ConversationOptions<'_>,
    selected: &mut BTreeMap<usize, Excerpt>,
) {
    let adjacent = |i: usize, selected: &BTreeMap<usize, Excerpt>| {
        (i > 0 && selected.contains_key(&(i - 1)) && turns[i].follows(&turns[i - 1]))
            || (selected.contains_key(&(i + 1)) && turns[i + 1].follows(&turns[i]))
    };
    let paired_score = |i: usize, selected: &BTreeMap<usize, Excerpt>| {
        scores[i].total + if adjacent(i, selected) { 1.5 } else { 0.0 }
    };
    let mut order: Vec<_> = (0..turns.len())
        .filter(|i| !selected.contains_key(i))
        .collect();
    order.sort_by(|&a, &b| {
        paired_score(b, selected)
            .total_cmp(&paired_score(a, selected))
            .then(a.cmp(&b))
    });
    let relevant = |i: usize, selected: &BTreeMap<usize, Excerpt>| {
        !opts.focused
            || opts.prefer_assistant
            || scores[i].direct
            || !turns[i].anchor.is_empty()
            || adjacent(i, selected)
    };
    for &i in &order {
        if scores[i].total <= 0.0 || !relevant(i, selected) {
            continue;
        }
        let len = turns[i].text.chars().count();
        if len < remaining && (turns[i].role != "assistant" || len <= reply_budget) {
            remaining -= len + 1;
            selected.insert(i, turns[i].whole());
        }
    }

    // Use any spare space for one oversized turn, including its separator.
    if remaining > 1
        && let Some(i) = order
            .into_iter()
            .filter(|&i| !selected.contains_key(&i) && relevant(i, selected))
            .max_by(|&a, &b| {
                paired_score(a, selected)
                    .total_cmp(&paired_score(b, selected))
                    .then(b.cmp(&a))
            })
        && paired_score(i, selected) > 0.0
    {
        let turn = &turns[i];
        let cap = if turn.role == "assistant" {
            turn.excerpt_limit(remaining - 1, reply_budget)
        } else {
            remaining - 1
        };
        // Even a short reply can complete a question. Leave room for its text.
        let reply = opts.focused
            && turn.role == "assistant"
            && i > 0
            && turns[i - 1].role == "user"
            && turn.follows(&turns[i - 1])
            && selected.contains_key(&(i - 1));
        if remaining > 256 || (reply && cap > turn.speaker().chars().count() + ELLIPSES) {
            selected.insert(i, clip_turn(turn, terms, cap, opts));
        }
    }
}

/// For chronology questions, spread part of the budget across the
/// transcript. Each bucket contributes a relevant, preferably new topic.
fn outline(
    turns: &[ConversationTurn<'_>],
    scores: &[Score],
    terms: &[(ConversationTerm, f64)],
    first: usize,
    allowance: usize,
    opts: &ConversationOptions<'_>,
) -> BTreeMap<usize, Excerpt> {
    // Keep enough room for a speaker label and a short sentence.
    const MIN_SHARE: usize = 64;

    let mut selected = BTreeMap::new();
    if opts.outline_buckets == 0 {
        return selected;
    }
    // On large transcripts reuse the turn scores instead of scanning
    // the full text a second time for novelty and milestone cues.
    let detailed = turns.iter().map(|turn| turn.text.len()).sum::<usize>() <= 2_000_000;
    let buckets = opts
        .outline_buckets
        .min(turns.len().div_ceil(2))
        .min(allowance / MIN_SHARE);
    let mut samples = Vec::with_capacity(buckets);
    let mut seen = BTreeSet::new();
    for bucket in 0..buckets {
        let start = bucket * turns.len() / buckets;
        let end = (bucket + 1) * turns.len() / buckets;
        let mut best = None;
        for i in start..end {
            let mut score = scores[i].lexical * 2.0 + scores[i].total * 0.5;
            if turns[i].role == "user" {
                score += 1.5;
            }
            if detailed {
                score += lexical_novelty(&turns[i].lower, &seen);
                if has_milestone_cue(&turns[i].lower) {
                    score += 0.5;
                }
            }
            let matched_user = opts.focused
                && !opts.prefer_assistant
                && turns[i].role == "user"
                && scores[i].direct;
            if best.is_none_or(|(_, prev)| (matched_user, score) > prev) {
                best = Some((i, (matched_user, score)));
            }
        }
        let (i, _) = best.expect("each bucket spans at least one turn");
        if i == first {
            continue;
        }
        if detailed {
            seen.extend(novelty_tokens(&turns[i].lower));
        }
        let cost = turns[i].text.chars().take(CONTEXT_CHARS).count() + 1;
        samples.push((cost, i));
    }

    // Keep as many events whole as possible. Reserve a short excerpt for
    // each other interval, then divide the rest evenly among long turns.
    samples.sort_unstable();
    let mut remaining = allowance;
    for (n, &(cost, i)) in samples.iter().enumerate() {
        let left = samples.len() - n;
        let available = (remaining - (left - 1) * MIN_SHARE).min(CONTEXT_CHARS);
        let share = if cost <= available {
            cost
        } else {
            (remaining / left).min(CONTEXT_CHARS)
        };
        let excerpt = clip_turn(&turns[i], terms, share - 1, opts);
        remaining -= excerpt.text.chars().count() + 1;
        selected.insert(i, excerpt);
    }
    selected
}

/// Coalesces adjacent turns in reading order. A date boundary always
/// starts a new passage so dates and byte spans describe the same source.
fn passages(
    turns: &[ConversationTurn<'_>],
    selected: BTreeMap<usize, Excerpt>,
    scores: &[Score],
    meta: &PageMeta,
    opts: &ConversationOptions<'_>,
) -> Vec<Passage> {
    let mut groups: Vec<(f64, Passage)> = Vec::new();
    let mut previous = None;
    for (idx, excerpt) in selected {
        let (text, anchor) = (excerpt.text, excerpt.anchor);
        let turn = &turns[idx];
        let heading = turn.heading;
        let heading_line = heading.map(|h| h.line_number);
        let adjacent = previous.is_some_and(|last| turn.follows(last));
        previous = Some(turn);
        let resolve = |passage: &mut Passage| {
            if opts.resolve_dates
                && let Some(timestamp) = passage.event_at.or(meta.created_at)
            {
                resolve_relative_dates(
                    turn.text,
                    timestamp,
                    &excerpt.windows,
                    &mut passage.resolved_dates,
                );
            }
        };
        if let Some((score, last)) = groups.last_mut()
            && adjacent
        {
            if !anchor.is_empty() && (last.anchor.is_empty() || scores[idx].total > *score) {
                let base = last.text.len() + 1;
                last.anchor = base + anchor.start..base + anchor.end;
            }
            *score = score.max(scores[idx].total);
            last.text.push('\n');
            last.text.push_str(&text);
            last.span.line_end = turn.span.line_end;
            last.span.byte_end = turn.span.byte_end;
            if last.role.as_deref() != Some(turn.role) {
                last.role = Some("mixed".to_owned());
            }
            resolve(last);
            continue;
        }
        let (event_date, event_at) = heading.and_then(|h| h.date.as_ref()).map_or_else(
            || (meta.event_date.clone(), meta.event_at),
            |(date, time)| (Some(date.clone()), Some(*time)),
        );
        let mut passage = Passage {
            span: turn.span,
            heading: heading.map(|h| h.text.clone()),
            heading_line,
            event_date,
            event_at,
            text,
            anchor,
            match_field: None,
            role: Some(turn.role.to_owned()),
            resolved_dates: Vec::new(),
        };
        resolve(&mut passage);
        groups.push((scores[idx].total, passage));
    }

    // Keep the matching group ahead of context until the byte budget
    // has been applied. Ties favor earlier turns.
    groups.sort_by(|a, b| {
        a.1.anchor
            .is_empty()
            .cmp(&b.1.anchor.is_empty())
            .then_with(|| b.0.total_cmp(&a.0))
    });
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
    // A transcript can name its user and label only the replies.
    // A label that first appears inside a reply is not that user.
    let named_user = speakers.len() == 1
        && starts
            .iter()
            .all(|&(i, role)| role == "assistant" && names[0].0 < i);
    if repeated && (starts.len() < 2 || named_user) {
        starts.extend(names);
        starts.sort_unstable();
    } else if starts.len() < 2 {
        return Vec::new();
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
        let at = map.lines[start].decoded_start;
        turns.push(ConversationTurn {
            ordinal: i,
            role,
            anchor: 0..0,
            heading,
            span: map.span_for_lines(start, end),
            text,
            offset: at,
            lower: text.to_ascii_lowercase(),
        });
    }
    turns
}

/// Every highlight must belong to a speaker to replace the indexed
/// passage. Chunk offsets are raw bytes, while highlights and turn
/// text use normalized newlines.
fn anchor_turns(
    map: &LineMap<'_>,
    turns: &mut [ConversationTurn<'_>],
    evidence: &ConversationEvidence<'_>,
) -> bool {
    let Some(base) = map.decoded_offset(evidence.chunk_start) else {
        return false;
    };
    let mut remaining = evidence.matches;
    for turn in turns {
        let end = turn.offset + turn.text.len();
        let count = remaining.partition_point(|&(_, stop)| base + stop <= end);
        if let Some(&(pos, _)) = remaining[..count].first() {
            if base + pos < turn.offset {
                return false;
            }
            let hit = match_anchor(&map.text[base..], &remaining[..count]);
            turn.anchor = base + hit.start - turn.offset..base + hit.end - turn.offset;
            remaining = &remaining[count..];
        }
    }
    !evidence.matches.is_empty() && remaining.is_empty()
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
    turn: &ConversationTurn<'_>,
    terms: &[(ConversationTerm, f64)],
    max_chars: usize,
    opts: &ConversationOptions<'_>,
) -> Excerpt {
    let source = turn.text;
    if source.chars().nth(max_chars).is_none() {
        return turn.whole();
    }
    let prefix = turn.speaker();
    let body = &source[prefix.len()..];
    // Reserve room for a leading and a trailing ellipsis.
    let budget = max_chars.saturating_sub(prefix.chars().count() + ELLIPSES);

    // A lexical score can favor a substring, or miss a folded accent.
    // Keep the actual indexed match even then, using its source offset.
    let centered = |focus: Range<usize>| {
        let (prefix, body) = if budget > 0
            && focus.start >= prefix.len()
            && source[focus.clone()].chars().count() <= budget
        {
            (prefix, body)
        } else {
            ("", source)
        };
        let at = focus.start - prefix.len()..focus.end - prefix.len();
        let mut clip = clip_around(body, at, max_chars - prefix.chars().count());
        clip.text.insert_str(0, prefix);
        let window = prefix.len() + clip.source.start..prefix.len() + clip.source.end;
        Excerpt {
            text: clip.text,
            anchor: prefix.len() + clip.anchor.start..prefix.len() + clip.anchor.end,
            windows: vec![window],
        }
    };
    if budget == 0 || text::strip(body).is_empty() {
        return centered(turn.anchor.clone());
    }
    // Split only before whitespace and keep the original separators.
    // Punctuation inside a price, URL or abbreviation belongs to the text.
    let mut start = 0;
    let mut sentences = Vec::new();
    for end in body
        .match_indices(['.', '!', '?', '\n'])
        .filter(|&(at, mark)| {
            mark == "\n" || body[at + 1..].starts_with(|ch| unicode::WHITESPACE.contains(ch))
        })
        .map(|(at, _)| at + 1)
        .chain(std::iter::once(body.len()))
    {
        let sentence = &body[start..end];
        let offset = prefix.len() + start;
        start = end;
        if sentence.is_empty() {
            continue;
        }
        let lower = &turn.lower[offset..offset + sentence.len()];
        let matched = terms
            .iter()
            .enumerate()
            .filter_map(|(i, (term, _))| term.find(lower, turn.offset + offset).map(|pos| (i, pos)))
            .collect();
        sentences.push(Sentence {
            offset,
            text: sentence,
            chars: sentence.chars().count(),
            matched,
            operand: opts.prefer_operands && has_numeric_or_date_operand(lower),
        });
    }
    let selected = select_sentences(&sentences, terms, budget, opts.focused);
    let mut text = String::from(prefix);
    let mut anchor = 0..0;
    let mut windows: Vec<Range<usize>> = Vec::new();
    let mut next = 0;
    for i in selected {
        let sentence = &sentences[i];
        if sentence.chars > budget {
            let position = sentence
                .matched
                .iter()
                .max_by(|&&(a, _), &&(b, _)| terms[a].1.total_cmp(&terms[b].1))
                .map_or(0, |&(_, pos)| pos);
            let at = sentence.offset + position;
            let focus = if turn.anchor.is_empty() {
                at..at
            } else {
                turn.anchor.clone()
            };
            return centered(focus);
        }
        if i > next {
            text.push_str(if next == 0 { "... " } else { " ... " });
        }
        let end = sentence.offset + sentence.text.len();
        if let Some(window) = windows.last_mut()
            && i == next
        {
            window.end = end;
        } else {
            windows.push(sentence.offset..end);
        }
        if sentence.offset <= turn.anchor.start && turn.anchor.end <= end {
            let start = text.len() + turn.anchor.start - sentence.offset;
            anchor = start..start + turn.anchor.len();
        }
        text.push_str(sentence.text);
        next = i + 1;
    }
    if next < sentences.len() {
        text.push_str(" ...");
    }
    if anchor.is_empty() && !turn.anchor.is_empty() {
        return centered(turn.anchor.clone());
    }
    Excerpt {
        text,
        anchor,
        windows,
    }
}

struct Sentence<'a> {
    offset: usize,
    text: &'a str,
    chars: usize,
    matched: Vec<(usize, usize)>,
    operand: bool,
}

/// Choose the strongest sentence first. Each further sentence must fit and
/// gains the most from terms the excerpt does not yet include.
fn select_sentences(
    sentences: &[Sentence<'_>],
    terms: &[(ConversationTerm, f64)],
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
            if *left > 0
                && used + sentences[*left - 1].chars <= budget
                && selected.insert(*left - 1)
            {
                *left -= 1;
                used += sentences[*left].chars;
                grew = true;
            }
            if *right + 1 < sentences.len()
                && used + sentences[*right + 1].chars <= budget
                && selected.insert(*right + 1)
            {
                *right += 1;
                used += sentences[*right].chars;
                grew = true;
            }
        }
        if !grew {
            return selected;
        }
    }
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
fn lexical_novelty(lower: &str, seen: &BTreeSet<&str>) -> f64 {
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

    use super::ConversationEvidence;
    use super::ConversationOptions;
    use super::build_conversation_passages;
    use crate::evidence::LineMap;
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
        let at = source.replace("\r\n", "\n").find("ferry").expect("match");
        let passages = build_conversation_passages(
            &LineMap::from_raw_bytes(source.as_bytes()).expect("valid text"),
            &ConversationEvidence {
                query_terms: &["ferry".to_owned()],
                chunk_start: 0,
                matches: &[(at, at + "ferry".len())],
                scored_spans: &[(0, source.len() as u64, 1.0)],
            },
            |_| Ok(Vec::new()),
            &PageMeta::default(),
            source.len(),
            &ConversationOptions::default(),
            |date| date.is_some_and(|time| time < before),
        )
        .expect("conversation passages");
        assert_eq!(passages.len(), 1);
        let turn = &passages[0];
        assert_eq!(turn.role.as_deref(), Some("user"));
        assert_eq!(turn.heading.as_deref(), Some("### Notes"));
        assert_eq!(turn.event_date.as_deref(), Some("2024-03-10"));
        assert_eq!(turn.span.line_end, 7);
        assert!(turn.text.ends_with("assistant: example\n~~~"));
    }

    /// Checks that a limit keeps whole exchanges and gives priority
    /// to the strongest match at the end of a transcript.
    #[test]
    fn a_passage_limit_prioritizes_the_best_exchange() {
        let source = "# Plan\nuser: Take the ferry.\n\
            # Booking\nuser: Where is the ferry ticket?\nassistant: In your inbox.\n\
            # Departure\nuser: Is the ferry schedule on the ticket?\nassistant: Yes.\n";
        let terms = ["ferry", "schedule", "ticket"].map(str::to_owned);
        let start = source.find("schedule").expect("match");
        for (count, expected) in [
            (1, &["# Departure"][..]),
            (2, &["# Departure", "# Booking"][..]),
        ] {
            let options = ConversationOptions {
                max_passages: NonZeroUsize::new(count),
                ..ConversationOptions::default()
            };
            let passages = build_conversation_passages(
                &LineMap::from_raw_bytes(source.as_bytes()).expect("valid text"),
                &ConversationEvidence {
                    query_terms: &terms,
                    chunk_start: 0,
                    matches: &[(start, start + "schedule".len())],
                    scored_spans: &[(0, source.len() as u64, 1.0)],
                },
                |_| Ok(Vec::new()),
                &PageMeta::default(),
                source.len(),
                &options,
                |_| true,
            )
            .expect("conversation passages");
            let headings: Vec<_> = passages
                .iter()
                .filter_map(|p| p.heading.as_deref())
                .collect();
            assert_eq!(headings, expected);
            assert!(passages.iter().all(|p| p.role.as_deref() == Some("mixed")));
        }
    }
}
