//! Dialogue and indexed prose share one character budget per page.
//! Selection favors the match. The caller restores reading order after
//! applying the byte limit to the complete response.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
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

/// How to choose, clip and group speaker turns for one page.
#[derive(Debug, Clone, Default)]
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
    /// Explicit per-page limit on groups of adjacent turns.
    pub(crate) max_passages: Option<NonZeroUsize>,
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
    let options = ConversationOptions {
        weighted_terms: if indexed_terms.is_empty() {
            options.weighted_terms
        } else {
            &indexed_terms
        },
        ..*options
    };

    let limit = options.max_passages.map_or(usize::MAX, NonZeroUsize::get);
    let render = |turns: &[Turn<'_>], selection: Selection| {
        passages(
            turns,
            selection.excerpts,
            evidence.meta,
            options.resolve_dates,
        )
    };
    let dialogue = |turns: &mut [Turn<'_>], budget| {
        score::turns(turns, evidence, &options);
        selection::select(turns, budget, evidence.context_chars, &options)
    };

    if transcript::anchor(map, &mut turns, evidence, &options) {
        let mut selection = dialogue(&mut turns, max_chars);
        let mut extra = Vec::new();
        if options.focused
            && limit > 1
            && evidence.scored_spans.len() > 1
            && let Some((budget, slots)) = selection.room_for_prose(&turns, max_chars, limit)
        {
            let prose = transcript::prose_spans(map, &turns);
            extra = indexed(Some((budget, &prose)))?;
            extra.truncate(slots);
            if let Some(i) = selection.optional_response
                && remaining_chars(&extra, budget) < turns[i].char_count()
            {
                selection.excerpts.remove(&i);
            }
        }
        let mut result = render(&turns, selection);
        result.extend(extra);
        result.truncate(limit);
        return Ok(result);
    }

    // A heading or introduction supplied part of the match. Keep its
    // indexed citation and skip any turns already quoted there.
    let mut result = indexed(None)?;
    if options.focused && result.len() < limit {
        let remaining = remaining_chars(&result, max_chars);
        if remaining > 0 {
            turns.retain(|turn| !result.iter().any(|passage| turn.overlaps(&passage.span)));
            let selection = dialogue(&mut turns, remaining);
            result.extend(render(&turns, selection));
            result.truncate(limit);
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
}

impl Selection {
    /// A citation with no slot must never displace a follow-up.
    /// Only a response at the end of a group is optional.
    fn room_for_prose(
        &self,
        turns: &[Turn<'_>],
        mut budget: usize,
        mut slots: usize,
    ) -> Option<(usize, usize)> {
        let mut previous = None;
        for (&i, excerpt) in &self.excerpts {
            if Some(i) == self.optional_response {
                continue;
            }
            if previous.is_none_or(|prior| !turns[i].follows(prior)) {
                slots = slots.checked_sub(1)?;
            }
            previous = Some(&turns[i]);
            // A newline inside one group costs as much as a separator between two.
            budget = budget.checked_sub(excerpt.text.chars().count() + 1)?;
        }
        (budget > 0 && slots > 0).then_some((budget, slots))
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
    /// ASCII folding preserves byte positions for indexed terms.
    lower: String,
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

/// Coalesces adjacent turns in source order without crossing a heading.
fn passages(
    turns: &[Turn<'_>],
    selected: BTreeMap<usize, Excerpt>,
    meta: &PageMeta,
    resolve_dates: bool,
) -> Vec<Passage> {
    let mut groups: Vec<(f64, Passage)> = Vec::new();
    let mut previous = None;
    for (index, excerpt) in selected {
        let turn = &turns[index];
        let role = turn.role.as_str();
        let Excerpt {
            text,
            anchor,
            windows,
        } = excerpt;
        let passage = if let Some((score, last)) = groups.last_mut()
            && previous.is_some_and(|prior| turn.follows(prior))
        {
            if !anchor.is_empty() && (last.anchor.is_empty() || turn.score.total > *score) {
                let base = last.text.len() + 1;
                last.anchor = base + anchor.start..base + anchor.end;
            }
            *score = score.max(turn.score.total);
            last.text.push('\n');
            last.text.push_str(&text);
            last.span.line_end = turn.span.line_end;
            last.span.byte_end = turn.span.byte_end;
            if last.role.as_deref() != Some(role) {
                last.role = Some("mixed".to_owned());
            }
            last
        } else {
            let passage =
                Passage::from_body(turn.span, turn.heading, meta, text, anchor, Some(role));
            &mut groups.push_mut((turn.score.total, passage)).1
        };
        previous = Some(turn);

        // Resolve against intact phrases, reporting only fully visible dates.
        if resolve_dates && let Some(timestamp) = passage.event_at.or(meta.created_at) {
            resolve_relative_dates(turn.text, timestamp, &windows, &mut passage.resolved_dates);
        }
    }

    // Apply byte limits to matching groups before context. A stable sort
    // keeps earlier groups first on ties.
    groups.sort_by(|(left_score, left), (right_score, right)| {
        left.anchor
            .is_empty()
            .cmp(&right.anchor.is_empty())
            .then_with(|| right_score.total_cmp(left_score))
    });
    groups.into_iter().map(|(_, passage)| passage).collect()
}
