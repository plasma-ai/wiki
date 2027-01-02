//! Dialogue and indexed prose share one character budget per page.
//! Selection favors the match. The caller restores reading order after
//! applying the byte limit to the complete response.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::mem;
use std::ops::Range;

use crate::evidence::HeadingRecord;
use crate::evidence::LineMap;
use crate::evidence::PageMeta;
use crate::evidence::Passage;
use crate::evidence::SourceSpan;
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
    /// Returns the first match relative to the given turn or sentence.
    fn find_in(&self, turn: &Turn<'_>, range: Range<usize>) -> Option<usize> {
        match self {
            Self::Literal(term) => {
                let lower = turn.lower.get_or_init(|| turn.text.to_ascii_lowercase());
                lower[range].find(term)
            }
            Self::Indexed(spans) => {
                let offset = turn.offset + range.start;
                let first = spans.partition_point(|&(start, _)| start < offset);
                let &(start, end) = spans.get(first)?;
                (end <= turn.offset + range.end).then_some(start - offset)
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
    /// Favor turns and sentences containing numbers.
    pub(crate) prefer_operands: bool,
    /// Prioritize assistant replies for questions about past recommendations.
    pub(crate) prefer_assistant: bool,
    /// Number of intervals to sample for an outline, or zero to skip it.
    pub(crate) outline_buckets: usize,
    /// Resolve dates against the unclipped speaker turns.
    pub(crate) resolve_dates: bool,
    /// Available passages, each of which can hold several adjacent turns.
    pub(crate) max_passages: usize,
}

/// Gives the source of the match first claim on the page budget.
pub(crate) fn build_conversation_passages(
    map: &LineMap<'_>,
    evidence: &ConversationEvidence<'_>,
    indexed: impl FnOnce(Option<(usize, &[SourceSpan])>) -> Result<Vec<Passage>, SearchError>,
    locate_terms: impl FnOnce() -> Result<Vec<(ConversationTerm, f64)>, SearchError>,
    max_chars: usize,
    options: &ConversationOptions<'_>,
    eligible: impl Fn(Option<i64>) -> bool,
) -> Result<Vec<Passage>, SearchError> {
    let mut turns = transcript::parse(map, eligible);
    if turns.is_empty() || max_chars == 0 {
        return indexed(None);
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

    let dialogue = |turns: &mut [Turn<'_>], budget, options: &ConversationOptions<'_>| {
        score::turns(turns, evidence, options);
        selection::select(turns, budget, evidence.context_chars, options)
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
        let mut result = passages(&turns, selection, evidence.meta, &options, budget);
        result.extend(extra);
        return Ok(result);
    }

    // A heading or introduction supplied part of the match. Keep its
    // indexed citation and skip any turns already quoted there.
    let mut result = indexed(None)?;
    if options.focused && result.len() < options.max_passages {
        let remaining = remaining_chars(&result, max_chars);
        if remaining > 0 {
            turns.retain(|turn| !result.iter().any(|passage| turn.overlaps(&passage.span)));
            options.max_passages -= result.len();
            let selection = dialogue(&mut turns, remaining, &options);
            result.extend(passages(
                &turns,
                selection,
                evidence.meta,
                &options,
                remaining,
            ));
        }
    }
    Ok(result)
}

/// Charge the separator before any additional text.
fn remaining_chars(passages: &[Passage], budget: usize) -> usize {
    passages.iter().fold(budget, |left, passage| {
        left.saturating_sub(passage.text.chars().count() + 1)
    })
}

#[derive(Default)]
struct Selection {
    excerpts: BTreeMap<usize, Excerpt>,
    /// A user's response without a match can yield to a separate citation.
    optional_response: Option<usize>,
    /// Reply index and character allowance before reserving space for user turns.
    reply_limit: Option<(usize, usize)>,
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
    /// Only literal matches need a folded copy. ASCII folding preserves byte offsets.
    lower: OnceCell<String>,
    score: Score,
}

impl Turn<'_> {
    fn matched(&self) -> bool {
        !self.anchor.is_empty() || self.score.direct
    }

    fn char_count(&self) -> usize {
        self.text.chars().count()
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
) -> Vec<Passage> {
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
    groups
        .into_iter()
        .map(|(_, _, group)| passage(turns, group, meta, options.resolve_dates))
        .collect()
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
