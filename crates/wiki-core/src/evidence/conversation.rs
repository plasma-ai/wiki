//! Dialogue and indexed prose share one character budget per page.
//! Selection favors the match. The caller restores reading order after
//! applying the byte limit to the complete response.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::mem;
use std::ops::Range;
use std::time::Instant;

use crate::evidence::HeadingRecord;
use crate::evidence::LineMap;
use crate::evidence::PageMeta;
use crate::evidence::Passage;
use crate::evidence::SourceSpan;
use crate::retrieval::SelectTimingsMs;
use crate::retrieval::SelectionStats;
use crate::search::SearchError;
use crate::temporal::resolve_relative_dates;

mod excerpt;
mod outline;
mod score;
mod selection;
mod transcript;

/// A focused reply or outline entry shares the page with other evidence.
const CONTEXT_CHARS: usize = 480;

/// The tokenizer reports matches relative to the decoded chunk, while
/// chunk offsets are raw file bytes.
pub(crate) struct ConversationEvidence<'a> {
    pub(crate) meta: &'a PageMeta,
    /// Soft limit for surrounding dialogue in a focused search.
    pub(crate) context_chars: usize,
    pub(crate) chunk_start: u64,
    pub(crate) matches: &'a [(usize, usize)],
    /// Ranked chunks as (start, end, relevance).
    pub(crate) scored_spans: &'a [(u64, u64, f64)],
}

/// Literal substrings or indexed token positions in the decoded page.
#[derive(Debug, Clone)]
pub(crate) enum ConversationTerm {
    Literal(String),
    Indexed(Vec<(usize, usize)>),
}

impl ConversationTerm {
    /// Returns the first match relative to the given turn or sentence slice.
    fn find_in(&self, turn: &Turn<'_>, range: Range<usize>) -> Option<usize> {
        match self {
            Self::Literal(term) => turn.lower()[range].find(term),
            Self::Indexed(spans) => {
                let offset = turn.offset + range.start;
                let first = spans.partition_point(|&(start, _)| start < offset);
                let &(start, end) = spans.get(first)?;
                (end <= offset + range.len()).then_some(start - offset)
            }
        }
    }

    /// Streaming check across turns ordered by non-decreasing `turn.offset`.
    /// Produces the exact same boolean result as `find_in(turn, 0..turn.text.len()).is_some()`.
    fn find_in_monotonic(&self, turn: &Turn<'_>, cursor: &mut usize) -> bool {
        match self {
            Self::Literal(term) => turn.lower().contains(term.as_str()),
            Self::Indexed(spans) => {
                let offset = turn.offset;
                while *cursor < spans.len() && spans[*cursor].0 < offset {
                    *cursor += 1;
                }
                spans
                    .get(*cursor)
                    .is_some_and(|&(_, end)| end <= offset + turn.text.len())
            }
        }
    }
}

/// How to choose, clip and group speaker turns for one page.
#[derive(Debug, Clone)]
pub(crate) struct ConversationOptions<'a> {
    /// Literal weights are shared by the query. Indexed positions replace
    /// them for one page when scoring uses the corpus.
    pub(crate) weighted_terms: &'a [(ConversationTerm, f64)],
    /// Prefer direct matches and allow several excerpts from one turn.
    pub(crate) focused: bool,
    /// Favor turns and sentences containing numbers or dates.
    pub(crate) prefer_operands: bool,
    /// Prioritize assistant replies for questions about past recommendations.
    pub(crate) prefer_assistant: bool,
    /// Number of intervals to sample for an outline, or zero to skip it.
    pub(crate) outline_buckets: usize,
    /// Resolve dates against the unclipped speaker turns.
    pub(crate) resolve_dates: bool,
    /// Available passages, each of which can hold several adjacent turns.
    pub(crate) max_passages: usize,
    /// Collect post-truncation turn survival counts for `WIKI_SEARCH_TRACE`.
    pub(crate) capture_trace: bool,
}

/// Gives the source of the match first claim on the page budget.
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper threading optional selection timings alongside page inputs"
)]
pub(crate) fn build_conversation_passages(
    map: &LineMap<'_>,
    evidence: &ConversationEvidence<'_>,
    indexed: impl FnOnce(Option<(usize, &[SourceSpan])>) -> Result<Vec<Passage>, SearchError>,
    locate_terms: impl FnOnce() -> Result<Vec<(ConversationTerm, f64)>, SearchError>,
    max_chars: usize,
    options: &ConversationOptions<'_>,
    eligible: impl Fn(Option<i64>) -> bool,
    mut timings: Option<&mut SelectTimingsMs>,
) -> Result<(Vec<Passage>, SelectionStats), SearchError> {
    let capture = timings.is_some();
    let t_parse = capture.then(Instant::now);
    let mut turns = transcript::parse(map, eligible);
    if let (Some(t), Some(out)) = (t_parse, timings.as_deref_mut()) {
        out.transcript_parse_ms += t.elapsed().as_secs_f64() * 1000.0;
    }
    if turns.is_empty() || max_chars == 0 {
        return Ok((indexed(None)?, SelectionStats::default()));
    }

    let indexed_terms = locate_terms()?;
    let mut options = ConversationOptions {
        weighted_terms: if indexed_terms.is_empty() {
            options.weighted_terms
        } else {
            &indexed_terms
        },
        ..*options
    };

    let mut dialogue = |turns: &mut [Turn<'_>], budget, options: &ConversationOptions<'_>| {
        let t_score = capture.then(Instant::now);
        score::turns(turns, evidence, options);
        if let (Some(t), Some(out)) = (t_score, timings.as_deref_mut()) {
            out.turn_score_ms += t.elapsed().as_secs_f64() * 1000.0;
        }
        let t_sel = capture.then(Instant::now);
        let selection = selection::select(turns, budget, evidence.context_chars, options);
        if let (Some(t), Some(out)) = (t_sel, timings.as_deref_mut()) {
            out.selection_ms += t.elapsed().as_secs_f64() * 1000.0;
        }
        selection
    };

    if transcript::anchor(map, &mut turns, evidence, &options) {
        let mut selection = dialogue(&mut turns, max_chars, &options);
        let extra =
            if options.focused && options.max_passages > 1 && evidence.scored_spans.len() > 1 {
                selection.add_prose(&turns, max_chars, &options, |budget| {
                    let prose = transcript::prose_spans(map, &turns);
                    indexed(Some((budget, &prose)))
                })?
            } else {
                Vec::new()
            };
        options.max_passages -= extra.len();
        let budget = remaining_chars(&extra, max_chars);
        let t_render = capture.then(Instant::now);
        let (mut result, stats) = passages(&turns, selection, evidence.meta, &options, budget);
        if let (Some(t), Some(out)) = (t_render, timings.as_deref_mut()) {
            out.excerpt_render_ms += t.elapsed().as_secs_f64() * 1000.0;
        }
        result.extend(extra);
        return Ok((result, stats));
    }

    // A heading or introduction supplied part of the match. Keep its
    // indexed citation and skip any turns already quoted there.
    let mut result = indexed(None)?;
    let mut stats = SelectionStats::default();
    if options.focused && result.len() < options.max_passages {
        let remaining = remaining_chars(&result, max_chars);
        if remaining > 0 {
            turns.retain(|turn| !result.iter().any(|passage| turn.overlaps(&passage.span)));
            options.max_passages -= result.len();
            let selection = dialogue(&mut turns, remaining, &options);
            let t_render = capture.then(Instant::now);
            let (dialogue_passages, dialogue_stats) =
                passages(&turns, selection, evidence.meta, &options, remaining);
            if let (Some(t), Some(out)) = (t_render, timings) {
                out.excerpt_render_ms += t.elapsed().as_secs_f64() * 1000.0;
            }
            stats = dialogue_stats;
            result.extend(dialogue_passages);
        }
    }
    Ok((result, stats))
}

/// Charge the separator before any additional text.
fn remaining_chars(passages: &[Passage], budget: usize) -> usize {
    passages.iter().fold(budget, |left, passage| {
        left.saturating_sub(passage.text.chars().count() + 1)
    })
}

#[derive(Default)]
struct SelectionTrace {
    outline: Vec<usize>,
    primary: Vec<usize>,
    coverage_reserved: Vec<usize>,
    coverage_expanded: Vec<usize>,
}

#[derive(Default)]
struct Selection {
    excerpts: BTreeMap<usize, Excerpt>,
    /// A user's response without a match can yield to a separate citation.
    optional_response: Option<usize>,
    /// Reply index and character allowance before reserving space for user turns.
    reply_limit: Option<(usize, usize)>,
    /// Turn-origin tracking populated only when `capture_trace` is enabled.
    trace: SelectionTrace,
}

impl Selection {
    /// A matching citation can displace a follow-up or a statement without
    /// its exchange. Count the passages we can actually show before clipping.
    fn add_prose(
        &mut self,
        turns: &[Turn<'_>],
        mut budget: usize,
        options: &ConversationOptions<'_>,
        indexed: impl FnOnce(usize) -> Result<Vec<Passage>, SearchError>,
    ) -> Result<Vec<Passage>, SearchError> {
        let mut slots = options.max_passages;
        // The response shares a passage. A detached group needs its own.
        let mut deferred = Vec::new();
        if self.optional_response.is_some() {
            deferred.push((self.optional_response.as_slice(), 0));
        }
        let indices: Vec<_> = self
            .excerpts
            .keys()
            .copied()
            .filter(|&i| Some(i) != self.optional_response)
            .collect();
        for group in indices.chunk_by(|&a, &b| turns[b].follows(&turns[a])) {
            if options.outline_buckets == 0 && !group.iter().any(|&i| turns[i].matched()) {
                deferred.push((group, 1));
                continue;
            }
            slots -= 1;
            for i in group {
                budget = budget.saturating_sub(self.excerpts[i].cost());
            }
            if slots == 0 || budget == 0 {
                return Ok(Vec::new());
            }
        }
        let mut extra = indexed(budget)?;
        if extra.is_empty() {
            return Ok(extra);
        }
        extra.truncate(slots);
        slots -= extra.len();
        // The last citation needs no trailing separator.
        budget = remaining_chars(&extra, budget.saturating_add(1));
        for (group, slot) in deferred {
            let cost: usize = group.iter().map(|i| self.excerpts[i].cost()).sum();
            if cost <= budget && slot <= slots {
                budget -= cost;
                slots -= slot;
            } else {
                for i in group {
                    self.excerpts.remove(i);
                }
            }
        }
        Ok(extra)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    User,
    Assistant,
    System,
}

impl Role {
    fn parse(label: &str) -> Option<Self> {
        match label {
            "user" | "human" => Some(Self::User),
            "assistant" | "ai" | "bot" => Some(Self::Assistant),
            "system" => Some(Self::System),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::System => "system",
        }
    }
}

struct Turn<'a> {
    /// Position before removing excluded or overlapping turns.
    ordinal: usize,
    role: Role,
    heading: Option<&'a HeadingRecord>,
    span: SourceSpan,
    text: &'a str,
    /// Highlight from the top-ranked chunk, in bytes relative to this turn.
    anchor: Range<usize>,
    /// Byte offset in the decoded page, for locating indexed terms.
    offset: usize,
    /// ASCII folding preserves byte positions for literal terms; skipped when indexed.
    lower: OnceCell<String>,
    /// Cached Unicode scalar count for fast repeated budget checks.
    chars: OnceCell<usize>,
    score: Score,
}

impl Turn<'_> {
    fn lower(&self) -> &str {
        self.lower
            .get_or_init(|| self.text.to_ascii_lowercase())
            .as_str()
    }

    fn matched(&self) -> bool {
        !self.anchor.is_empty() || self.score.direct
    }

    fn char_count(&self) -> usize {
        *self.chars.get_or_init(|| {
            if self.text.is_ascii() {
                self.text.len()
            } else {
                self.text.chars().count()
            }
        })
    }

    fn follows(&self, previous: &Self) -> bool {
        self.ordinal == previous.ordinal + 1 && self.heading == previous.heading
    }

    fn overlaps(&self, span: &SourceSpan) -> bool {
        self.span.byte_start < span.byte_end && self.span.byte_end > span.byte_start
    }

    fn anchor_chars(&self) -> usize {
        self.text[self.anchor.clone()].chars().count()
    }

    /// Keeps the complete indexed word whenever the caller's limit permits.
    fn excerpt_limit(&self, budget: usize, cap: usize) -> usize {
        budget.min(cap.max(self.anchor_chars()))
    }

    /// Includes the space or newline after the colon when present.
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

#[derive(Default)]
struct Score {
    lexical: f64,
    total: f64,
    direct: bool,
    /// Indices of matched query terms in `ConversationOptions::weighted_terms`.
    terms: Vec<usize>,
}

struct Excerpt {
    text: String,
    anchor: Range<usize>,
    /// Verbatim byte ranges in the turn, empty for a whole turn.
    windows: Vec<Range<usize>>,
}

impl Excerpt {
    /// A newline within a passage costs as much as a separator between passages.
    fn cost(&self) -> usize {
        self.text.chars().count() + 1
    }
}

/// Rank groups before rendering. A stable sort keeps earlier groups first on ties.
fn passages(
    turns: &[Turn<'_>],
    selection: Selection,
    meta: &PageMeta,
    options: &ConversationOptions<'_>,
    budget: usize,
) -> (Vec<Passage>, SelectionStats) {
    let trace = selection.trace;
    let mut selected: Vec<_> = selection.excerpts.into_iter().collect();
    let mut groups: Vec<_> = selected
        .chunk_by_mut(|(a, _), (b, _)| turns[*b].follows(&turns[*a]))
        .map(|group| {
            let anchored = group.iter().any(|(_, excerpt)| !excerpt.anchor.is_empty());
            let score = group
                .iter()
                .map(|(i, _)| turns[*i].score.total)
                .fold(0.0, f64::max);
            (anchored, score, group)
        })
        .collect();
    groups.sort_by(|(a, left, _), (b, right, _)| b.cmp(a).then_with(|| right.total_cmp(left)));
    if groups.len() > options.max_passages {
        groups.truncate(options.max_passages);
        // Return space from discarded groups to the visible turns.
        let cost: usize = groups
            .iter()
            .flat_map(|(_, _, group)| group.iter())
            .map(|(_, excerpt)| excerpt.cost())
            .sum();
        let mut spare = budget - cost.saturating_sub(1);
        let mut reply = None;
        for (i, excerpt) in groups.iter_mut().flat_map(|(_, _, group)| group.iter_mut()) {
            if excerpt.windows.is_empty() {
                continue;
            }
            let turn = &turns[*i];
            let used = excerpt.text.chars().count();
            let extra = turn.char_count().saturating_sub(used);
            if extra <= spare {
                *excerpt = turn.whole();
                spare -= extra;
            } else if let Some((index, limit)) = selection.reply_limit
                && index == *i
            {
                reply = Some((turn, excerpt, used, limit));
            }
        }
        // Finish whole turns first. A larger allowance can select different
        // sentences, so widen the reply only if every quoted range stays.
        if spare > 0
            && let Some((turn, excerpt, used, limit)) = reply
        {
            let wider = excerpt::clip(turn, (used + spare).min(limit), options);
            if excerpt.windows.iter().all(|old| {
                wider
                    .windows
                    .iter()
                    .any(|new| new.start <= old.start && old.end <= new.end)
            }) {
                *excerpt = wider;
            }
        }
    }
    let stats = if options.capture_trace {
        let mut survived = vec![false; turns.len()];
        for (_, _, group) in &groups {
            for (i, _) in group.iter() {
                survived[*i] = true;
            }
        }
        let mut dropped_matched_turns = 0usize;
        let mut top_dropped_score: Option<f64> = None;
        for (idx, turn) in turns.iter().enumerate() {
            if turn.matched() && !survived[idx] {
                dropped_matched_turns += 1;
                let score = turn.score.total;
                top_dropped_score = Some(top_dropped_score.map_or(score, |prev| prev.max(score)));
            }
        }
        SelectionStats {
            outline_turns: trace.outline.iter().filter(|&&i| survived[i]).count(),
            primary_turns: trace.primary.iter().filter(|&&i| survived[i]).count(),
            coverage_reserved_turns: trace
                .coverage_reserved
                .iter()
                .filter(|&&i| survived[i])
                .count(),
            coverage_expanded_turns: trace
                .coverage_expanded
                .iter()
                .filter(|&&i| survived[i])
                .count(),
            dropped_matched_turns,
            top_dropped_score,
        }
    } else {
        SelectionStats::default()
    };
    let rendered = groups
        .into_iter()
        .map(|(_, _, group)| passage(turns, group, meta, options.resolve_dates))
        .collect();
    (rendered, stats)
}

/// Coalesce adjacent turns in source order without crossing a heading.
fn passage(
    turns: &[Turn<'_>],
    group: &mut [(usize, Excerpt)],
    meta: &PageMeta,
    resolve_dates: bool,
) -> Passage {
    let first = &turns[group[0].0];
    let mut passage = Passage::from_body(
        first.span,
        first.heading,
        meta,
        String::new(),
        0..0,
        Some(first.role.as_str()),
    );
    let mut score: f64 = 0.0;
    for (i, excerpt) in group {
        let turn = &turns[*i];
        let base = if passage.text.is_empty() {
            passage.text = mem::take(&mut excerpt.text);
            0
        } else {
            passage.text.push('\n');
            let start = passage.text.len();
            passage.text.push_str(&excerpt.text);
            start
        };
        let anchor = &excerpt.anchor;
        if !anchor.is_empty() && (passage.anchor.is_empty() || turn.score.total > score) {
            passage.anchor = base + anchor.start..base + anchor.end;
        }
        score = score.max(turn.score.total);
        passage.span.line_end = turn.span.line_end;
        passage.span.byte_end = turn.span.byte_end;
        if passage.role.as_deref() != Some(turn.role.as_str()) {
            passage.role = Some("mixed".to_owned());
        }
        // Resolve against intact phrases, reporting only fully visible dates.
        if resolve_dates && let Some(timestamp) = passage.event_at.or(meta.created_at) {
            resolve_relative_dates(
                turn.text,
                timestamp,
                &excerpt.windows,
                &mut passage.resolved_dates,
            );
        }
    }
    passage
}
