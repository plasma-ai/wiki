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
    let may_add_prose = options.focused && limit > 1 && evidence.scored_spans.len() > 1;
    let dialogue = |turns: &mut [Turn<'_>], budget| {
        score::turns(turns, evidence, &options);
        let selected = selection::select(turns, budget, max_chars, &options, may_add_prose);
        passages(turns, selected, evidence.meta, options.resolve_dates)
    };

    if transcript::anchor(map, &mut turns, evidence) {
        let mut result = dialogue(&mut turns, max_chars);
        result.truncate(limit);
        if may_add_prose && let Some(budget) = supplement_budget(&result, limit, max_chars) {
            let prose = transcript::prose_spans(map, &turns);
            result.extend(indexed(Some((budget, &prose)))?);
            result.truncate(limit);
        }
        return Ok(result);
    }

    // A heading or introduction supplied part of the match. Keep its
    // indexed citation and skip any turns already quoted there.
    let mut result = indexed(None)?;
    if options.focused
        && let Some(budget) = supplement_budget(&result, limit, max_chars)
    {
        turns.retain(|turn| !result.iter().any(|passage| turn.overlaps(&passage.span)));
        result.extend(dialogue(&mut turns, budget));
        result.truncate(limit);
    }
    Ok(result)
}

/// Reserves a separator before each additional excerpt, if another can fit.
fn supplement_budget(passages: &[Passage], limit: usize, max_chars: usize) -> Option<usize> {
    if passages.len() >= limit {
        return None;
    }
    let remaining = passages.iter().fold(max_chars, |budget, passage| {
        budget.saturating_sub(passage.text.chars().count() + 1)
    });
    (remaining > 0).then_some(remaining)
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
    fn follows(&self, previous: &Self) -> bool {
        self.ordinal == previous.ordinal + 1 && self.heading == previous.heading
    }

    fn overlaps(&self, span: &SourceSpan) -> bool {
        self.span.byte_start < span.byte_end && self.span.byte_end > span.byte_start
    }

    /// Keeps the complete indexed word whenever the caller's limit permits.
    fn excerpt_limit(&self, budget: usize, cap: usize) -> usize {
        let matched = self.text[self.anchor.clone()].chars().count();
        budget.min(cap.max(matched))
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
