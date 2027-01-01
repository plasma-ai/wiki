//! Passage selection, dialogue reconstruction and per-page character budgets.

use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::Path;
use std::time::Instant;

use rusqlite::Connection;
use rusqlite::Statement;
use rusqlite::params_from_iter;
use rusqlite::types::Value;
use sha2::Digest as _;
use sha2::Sha256;

use super::CHUNK_ROWS;
use super::ChunkRow;
use super::DEFAULT_TURN_BUDGET;
use super::Eligibility;
use super::PassageQuery;
use super::PassageSearchOptions;
use super::VersionFilter;
use super::fresh_lines;
use super::lookup;
use super::lookup::Highlights;
use super::map_chunk_row;
use super::ranking::Candidates;
use super::ranking::RankedPage;
use super::ranking::ScoredChunk;
use super::terms;
use super::trace::MAX_TRACED_PAGES;
use super::trace::PageTrace;
use super::trace::PorterFallbackTrace;
use super::trace::SelectTimingsMs;
use super::trace::SelectionStats;
use crate::context::Context;
use crate::evidence::ConversationEvidence;
use crate::evidence::ConversationOptions;
use crate::evidence::ConversationTerm;
use crate::evidence::EvidenceHit;
use crate::evidence::LineMap;
use crate::evidence::PageMeta;
use crate::evidence::Passage;
use crate::evidence::SourceSpan;
use crate::evidence::build_conversation_passages;
use crate::evidence::clip_around;
use crate::evidence::match_anchor;
use crate::evidence::parse_atx_heading;
use crate::read;
use crate::relative::RelativePath;
use crate::retrieval_index::PageDigest;
use crate::search::SearchError;
use crate::temporal::ResolvedDate;
use crate::temporal::format_date;
use crate::temporal::resolve_relative_dates;

const DEFAULT_INDEXED_PASSAGES: usize = 2;
const CONVERSATION_ANCHORS: usize = 4;
const FOCUSED_ANCHORS: usize = 24;
const FOCUSED_ANCHOR_TARGET: usize = 64;

/// The leading chunks count toward both facet coverage and dialogue scoring.
/// The full ranked list remains available for indexed passages.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub(super) anchor_pool: usize,
    indexed: usize,
    focused: bool,
}

impl Limits {
    pub(super) fn new(options: &PassageSearchOptions) -> Self {
        let indexed = options
            .passages
            .map_or(DEFAULT_INDEXED_PASSAGES, NonZeroUsize::get);
        let focused = options.conversation && options.focused;
        let anchor_pool = if focused {
            indexed.max(FOCUSED_ANCHORS)
        } else if options.conversation {
            indexed.max(CONVERSATION_ANCHORS)
        } else {
            indexed
        };
        Self {
            anchor_pool,
            indexed,
            focused,
        }
    }

    // Share the focused anchor target across pages, always leaving room
    // for the requested number of indexed passages on each page.
    fn anchors_per_page(self, pages: usize) -> usize {
        if !self.focused {
            return self.anchor_pool;
        }
        (FOCUSED_ANCHOR_TARGET / pages.max(1))
            .clamp(CONVERSATION_ANCHORS, FOCUSED_ANCHORS)
            .max(self.indexed)
    }
}

#[derive(Default)]
pub(super) struct SelectTrace {
    pub(super) turn_budget_base: usize,
    pub(super) turn_budget_effective: usize,
    pub(super) budget_expansion_reason: &'static str,
    pub(super) pages: Vec<PageTrace>,
    pub(super) timings: SelectTimingsMs,
}

#[derive(Clone, Copy)]
pub(super) enum SharedBudget {
    Unconstrained,
    Capped(usize),
}

pub(super) struct SelectBatch<'a> {
    pub(super) pages: Vec<RankedPage<'a>>,
    pub(super) shared_budget: SharedBudget,
    pub(super) rank_offset: usize,
    pub(super) is_continuation: bool,
}

fn turn_cap(options: &PassageSearchOptions, pages: usize, shared: SharedBudget) -> usize {
    let base = options
        .turn_budget
        .map_or(DEFAULT_TURN_BUDGET, NonZeroUsize::get);
    match (options.expand_budget, shared, NonZeroUsize::new(pages)) {
        (true, SharedBudget::Capped(total), Some(count)) => base.max(total / count),
        _ => base,
    }
}

pub(super) fn select(
    search: &PassageQuery<'_>,
    candidates: &Candidates,
    batch: SelectBatch<'_>,
    limits: Limits,
    conversation: &mut Option<Conversation<'_>>,
    context: Context<'_>,
    mut trace_out: Option<&mut SelectTrace>,
) -> Result<Vec<EvidenceHit>, SearchError> {
    let SelectBatch {
        pages,
        shared_budget,
        rank_offset,
        is_continuation,
    } = batch;
    let options = search.options;
    let anchor_limit = limits.anchors_per_page(pages.len());
    let base_cap = options
        .turn_budget
        .map_or(DEFAULT_TURN_BUDGET, NonZeroUsize::get);
    let cap = turn_cap(options, pages.len(), shared_budget);
    let expansion_reason = if !pages.is_empty() && cap > base_cap {
        "expand_budget"
    } else {
        "none"
    };
    if let Some(t) = trace_out.as_deref_mut()
        && !is_continuation
    {
        t.turn_budget_base = base_cap;
        t.turn_budget_effective = cap;
        t.budget_expansion_reason = expansion_reason;
    }
    let budget_active = options.conversation;
    let budgets = match shared_budget {
        SharedBudget::Unconstrained => vec![cap; pages.len()],
        SharedBudget::Capped(0) => vec![0; pages.len()],
        SharedBudget::Capped(total) => page_budgets(&pages, cap, NonZeroUsize::new(total)),
    };
    let mut hits = Vec::with_capacity(pages.len());
    let mut iter = pages.into_iter().zip(budgets).enumerate();
    while let Some((idx, (page, budget))) = iter.next() {
        let rank = rank_offset + idx + 1;
        if budget == 0 {
            if let Some(t) = trace_out.as_deref_mut() {
                for (rem_idx, (rem_page, _)) in std::iter::once((idx, (page, budget))).chain(iter) {
                    if t.pages.len() >= MAX_TRACED_PAGES {
                        break;
                    }
                    let first = rem_page.chunks[0].row;
                    t.pages.push(PageTrace {
                        path: first.path.clone(),
                        rank: rank_offset + rem_idx + 1,
                        score: rem_page.chunks[0].score,
                        normalized_score: rem_page.chunks[0].normalized,
                        selected: false,
                        budget_active,
                        budget_chars: 0,
                        used_chars: 0,
                        charged_chars: 0,
                        spare_chars: 0,
                        passages: 0,
                        outline_turns: 0,
                        primary_turns: 0,
                        coverage_reserved_turns: 0,
                        coverage_expanded_turns: 0,
                        dropped_matched_turns: 0,
                        top_dropped_score: None,
                        porter_only: Some(rem_page.porter_only),
                        lead_relative_bm25: Some(rem_page.lead_relative_bm25),
                        timestamp_us: rem_page.timestamp(),
                        strict: Some(rem_page.strict),
                        attribute_supported: rem_page.traced_attribute_supported(),
                        porter_fallback: None,
                        final_window_digest: None,
                    });
                }
            }
            break;
        }
        context.check_interrupt()?;
        let page_porter_only = page.porter_only;
        let page_lead_relative_bm25 = page.lead_relative_bm25;
        let page_timestamp_us = page.timestamp();
        let page_strict = page.strict;
        let page_attr_supported = page.traced_attribute_supported();
        let mut chunks = page.chunks;
        let pool = limits.anchor_pool.min(chunks.len());
        if pool > anchor_limit {
            diversify(&mut chunks[..pool], anchor_limit);
        }
        let anchors = &chunks[..pool.min(anchor_limit)];
        let first = chunks[0].row;
        let meta = first.page_meta();
        let clipping =
            options.conversation || (options.anchor_first && !is_continuation && hits.is_empty());
        let highlights = |row: &ChunkRow| {
            if search.calendar || (!clipping && row.heading_span.is_none()) {
                return Ok(Highlights::Text(Vec::new()));
            }
            let expression = candidates.expression(row.chunk_id, &search.plan);
            let porter_only = candidates.is_porter_only(row.chunk_id);
            lookup::highlights(search, row, &expression, porter_only)
        };
        let capture = trace_out.is_some();
        let t_anchor = capture.then(Instant::now);
        let matches = highlights(first)?;
        if let (Some(t), Some(st)) = (t_anchor, trace_out.as_deref_mut()) {
            st.timings.anchor_highlight_ms += t.elapsed().as_secs_f64() * 1000.0;
        }
        let indexed = |supplement: Option<(usize, &[SourceSpan])>| {
            let (rows, limit, budget, source) = match supplement {
                Some((remaining, prose)) => (
                    &anchors[1..],
                    limits.indexed - 1,
                    remaining,
                    IndexedSource::Prose(prose),
                ),
                None => (
                    &chunks[..],
                    limits.indexed,
                    budget,
                    IndexedSource::Full(&matches),
                ),
            };
            indexed_passages(search, rows, limit, budget, source, highlights)
        };
        let mut page_timings = capture.then(SelectTimingsMs::default);
        let mut porter_fallback = None;
        let (passages, sel_stats) = if let Some(conversation) = conversation.as_mut()
            && first.match_field.is_none()
        {
            // Scale supporting dialogue from the original page cap. The shared
            // limit already favors stronger pages, so don't scale its share twice.
            let context_chars = portion(cap, anchors[0].normalized);
            let (passages, stats, fb) = conversation.passages(
                anchors,
                &meta,
                budget,
                context_chars,
                &matches,
                page_porter_only,
                indexed,
                page_timings.as_mut(),
            )?;
            porter_fallback = fb;
            (passages, stats)
        } else {
            (indexed(None)?, SelectionStats::default())
        };
        if let (Some(pt), Some(st)) = (page_timings.as_ref(), trace_out.as_deref_mut()) {
            st.timings.add_assign(pt);
        }

        if let Some(t) = trace_out.as_deref_mut()
            && t.pages.len() < MAX_TRACED_PAGES
        {
            let used_chars: usize = passages.iter().map(|p| p.text.chars().count()).sum();
            let charged_chars = used_chars + passages.len().saturating_sub(1);
            let window_digest = passage_window_digest(&passages);
            t.pages.push(PageTrace {
                path: first.path.clone(),
                rank,
                score: chunks[0].score,
                normalized_score: chunks[0].normalized,
                selected: true,
                budget_active,
                budget_chars: if budget_active { budget } else { 0 },
                used_chars,
                charged_chars,
                spare_chars: if budget_active {
                    budget.saturating_sub(charged_chars)
                } else {
                    0
                },
                passages: passages.len(),
                outline_turns: sel_stats.outline_turns,
                primary_turns: sel_stats.primary_turns,
                coverage_reserved_turns: sel_stats.coverage_reserved_turns,
                coverage_expanded_turns: sel_stats.coverage_expanded_turns,
                dropped_matched_turns: sel_stats.dropped_matched_turns,
                top_dropped_score: sel_stats.top_dropped_score,
                porter_only: Some(page_porter_only),
                lead_relative_bm25: Some(page_lead_relative_bm25),
                timestamp_us: page_timestamp_us,
                strict: Some(page_strict),
                attribute_supported: page_attr_supported,
                porter_fallback,
                final_window_digest: Some(window_digest),
            });
        }

        hits.push(EvidenceHit {
            path: first.path.clone(),
            score: chunks[0].score,
            normalized_score: chunks[0].normalized,
            meta,
            passages,
        });
    }
    Ok(hits)
}

/// Counts emitted characters plus inter-passage separators across hits.
pub(super) fn charged_chars(hits: &[EvidenceHit]) -> usize {
    hits.iter()
        .map(|hit| {
            let text_chars: usize = hit.passages.iter().map(|p| p.text.chars().count()).sum();
            text_chars + hit.passages.len().saturating_sub(1)
        })
        .sum()
}

/// Keeps the strongest anchors, then rewards distance from those selected.
fn diversify(chunks: &mut [ScoredChunk<'_>], limit: usize) {
    const KEEP_BY_RELEVANCE: usize = 2;
    const FULL_BONUS_CHUNKS: u64 = 20;
    const DISTANCE_BONUS: f64 = 0.35;
    const TIE_TOLERANCE: f64 = 1e-12;

    for index in KEEP_BY_RELEVANCE..limit {
        let (selected, remaining) = chunks.split_at_mut(index);
        let mut best = 0;
        let mut best_score = f64::NEG_INFINITY;
        for (position, candidate) in remaining.iter().enumerate() {
            let distance = selected
                .iter()
                .map(|chunk| chunk.row.ordinal.abs_diff(candidate.row.ordinal))
                .min()
                .expect("the leading anchors are already selected");
            let fraction = distance.min(FULL_BONUS_CHUNKS) as f64 / FULL_BONUS_CHUNKS as f64;
            let score = candidate.normalized + fraction * DISTANCE_BONUS;
            if score > best_score + TIE_TOLERANCE {
                best_score = score;
                best = position;
            }
        }
        // Keep the original rank order for subsequent ties.
        remaining[..=best].rotate_right(1);
    }
}

/// Round a fraction of a character up, within the caller's integer limit.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a nonnegative share rounded to whole characters"
)]
fn portion(chars: usize, fraction: f64) -> usize {
    chars.min((chars as f64 * fraction).ceil() as usize)
}

/// Split a shared limit by relevance. When a page reaches its own cap,
/// leave the surplus for lower ranks. Round up so earlier pages go first.
fn page_budgets(pages: &[RankedPage<'_>], cap: usize, total: Option<NonZeroUsize>) -> Vec<usize> {
    let mut budgets = vec![cap; pages.len()];
    let Some(total) = total else {
        return budgets;
    };
    if total.get() / cap >= pages.len() {
        return budgets;
    }

    let weights = pages.iter().map(|page| page.chunks[0].score);
    let mut sum = weights.clone().sum::<f64>();
    let mut remaining = total.get();
    for (rank, (budget, weight)) in budgets.iter_mut().zip(weights).enumerate() {
        // Leave one character for each later hit when possible. Facet
        // coverage can put a weaker page first, so also take any excess
        // that would put the remaining pages above their caps.
        let later = pages.len() - rank - 1;
        let minimum = remaining.saturating_sub(cap.saturating_mul(later));
        let maximum = remaining.saturating_sub(later).max(1).min(cap);
        *budget = portion(remaining, weight / sum).clamp(minimum, maximum);
        remaining -= *budget;
        sum -= weight;
    }
    budgets
}

pub(super) struct Conversation<'a> {
    root: &'a Path,
    connection: &'a Connection,
    version: VersionFilter,
    weights: terms::Weights,
    options: ConversationOptions<'a>,
}

impl<'a> Conversation<'a> {
    pub(super) fn new(
        search: &PassageQuery<'a>,
        root: &'a Path,
        literals: &'a [(ConversationTerm, f64)],
        weights: terms::Weights,
        outline: bool,
        pages: usize,
    ) -> Self {
        // Sample more of each conversation when there are few pages.
        const DETAILED_OUTLINE_PAGES: usize = 6;
        const DETAILED_BUCKETS: usize = 10;
        const BRIEF_BUCKETS: usize = 4;

        let options = search.options;
        let text = search.subject.text;
        let outline_buckets = if !outline {
            0
        } else if pages <= DETAILED_OUTLINE_PAGES {
            DETAILED_BUCKETS
        } else {
            BRIEF_BUCKETS
        };
        Self {
            root,
            connection: search.connection,
            version: search.eligibility.version,
            weights,
            options: ConversationOptions {
                max_passages: options.passages.map_or(usize::MAX, NonZeroUsize::get),
                resolve_dates: options.resolve_dates,
                weighted_terms: literals,
                focused: options.focused,
                prefer_operands: options.focused && terms::operand(text),
                prefer_assistant: options.focused && terms::assistant_recall(text),
                outline_buckets,
                capture_trace: options.capture_trace,
            },
        }
    }

    /// A changed page must use the stored passages so the reported offsets
    /// still agree with the text.
    #[expect(
        clippy::too_many_arguments,
        reason = "internal helper threading optional trace timings alongside page selection inputs"
    )]
    fn passages(
        &mut self,
        anchors: &[ScoredChunk<'_>],
        meta: &PageMeta,
        budget: usize,
        context_chars: usize,
        highlights: &Highlights,
        include_missing_porter: bool,
        indexed: impl FnOnce(Option<(usize, &[SourceSpan])>) -> Result<Vec<Passage>, SearchError>,
        mut timings: Option<&mut SelectTimingsMs>,
    ) -> Result<(Vec<Passage>, SelectionStats, Option<PorterFallbackTrace>), SearchError> {
        let matches = match highlights {
            Highlights::Text(spans) if !spans.is_empty() => spans.as_slice(),
            Highlights::Heading(..) if self.options.focused => &[],
            _ => return Ok((indexed(None)?, SelectionStats::default(), None)),
        };
        let capture = timings.is_some();
        let first = anchors[0].row;
        let Ok(relative) = RelativePath::new(first.path.as_str()) else {
            return Err(SearchError::MissingDocument);
        };
        let t_read = capture.then(Instant::now);
        let Ok(raw) = read::read_bytes(self.root, &relative) else {
            return Ok((indexed(None)?, SelectionStats::default(), None));
        };
        if let (Some(t), Some(out)) = (t_read, timings.as_deref_mut()) {
            out.source_read_ms += t.elapsed().as_secs_f64() * 1000.0;
        }
        let t_digest = capture.then(Instant::now);
        let digest: Vec<u8> = self.connection.query_row(
            "SELECT digest FROM pages WHERE id = ?",
            (first.page_id,),
            |row| row.get(0),
        )?;
        let actual: PageDigest = Sha256::digest(&raw).into();
        if let (Some(t), Some(out)) = (t_digest, timings.as_deref_mut()) {
            out.digest_ms += t.elapsed().as_secs_f64() * 1000.0;
        }
        if digest != actual {
            return Ok((indexed(None)?, SelectionStats::default(), None));
        }

        let scored_spans: Vec<_> = anchors
            .iter()
            .map(|hit| {
                (
                    hit.row.span.byte_start,
                    hit.row.span.byte_end,
                    hit.normalized,
                )
            })
            .collect();
        let evidence = ConversationEvidence {
            meta,
            context_chars,
            chunk_start: first.span.byte_start,
            matches,
            scored_spans: &scored_spans,
        };
        let t_map = capture.then(Instant::now);
        let Ok(map) = LineMap::from_raw_bytes(&raw) else {
            return Ok((indexed(None)?, SelectionStats::default(), None));
        };
        if let (Some(t), Some(out)) = (t_map, timings.as_deref_mut()) {
            out.line_map_ms += t.elapsed().as_secs_f64() * 1000.0;
        }
        let mut locate_timings = terms::LocateTimings::default();
        let mut fallback_trace = None;
        let result = build_conversation_passages(
            &map,
            &evidence,
            indexed,
            || {
                let (terms, lt, fb) = self.weights.conversation_terms(
                    self.connection,
                    first.page_id,
                    &map,
                    include_missing_porter,
                    capture,
                )?;
                locate_timings = lt;
                fallback_trace = fb;
                Ok(terms)
            },
            budget.min(raw.len()),
            &self.options,
            |date| self.version.includes_event(date.or(meta.timestamp())),
            timings.as_deref_mut(),
        );
        if let Some(out) = timings {
            out.positions_sql_ms += locate_timings.sql_ms;
            out.positions_decode_ms += locate_timings.decode_ms;
        }
        let (passages, stats) = result?;
        Ok((passages, stats, fallback_trace))
    }
}

/// Computes a compact 16-hex SHA-256 digest over final emitted passage byte ranges
/// and text lengths so within-page window drift is detected without storing text.
fn passage_window_digest(passages: &[Passage]) -> String {
    let mut hasher = Sha256::new();
    for p in passages {
        hasher.update(p.span.byte_start.to_le_bytes());
        hasher.update(p.span.byte_end.to_le_bytes());
        hasher.update((p.text.len() as u64).to_le_bytes());
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// A full search reuses the first hit. A supplement can cite only text
/// outside the speaker turns already considered for the page.
#[derive(Clone, Copy)]
enum IndexedSource<'a> {
    Full(&'a Highlights),
    Prose(&'a [SourceSpan]),
}

fn indexed_passages(
    search: &PassageQuery<'_>,
    chunks: &[ScoredChunk<'_>],
    max_passages: usize,
    mut budget: usize,
    source: IndexedSource<'_>,
    match_in: impl Fn(&ChunkRow) -> Result<Highlights, SearchError>,
) -> Result<Vec<Passage>, SearchError> {
    let mut passages = Vec::new();
    let options = search.options;
    let mut neighbors = if options.neighbors > 0 {
        Some(Neighbors::new(search)?)
    } else {
        None
    };
    let mut headings = BTreeSet::new();
    for (i, hit) in chunks.iter().enumerate() {
        if passages.len() >= max_passages || budget == 0 {
            break;
        }
        let anchor = hit.row;
        let mut matches = if i == 0
            && let IndexedSource::Full(first) = source
        {
            first
        } else {
            &match_in(anchor)?
        };
        if let Highlights::Heading(span, _) = matches
            && !headings.insert(span.line_start)
        {
            continue;
        }
        let mut scope = None;
        let mut prefix = None;
        let clipped;
        if let IndexedSource::Prose(ranges) = source
            && anchor.match_field.is_none()
            && let Highlights::Text(spans) = matches
        {
            let index = ranges.partition_point(|range| range.byte_end <= anchor.span.byte_start);
            let Some(range) = ranges
                .get(index)
                .filter(|range| range.byte_start <= anchor.span.byte_start)
            else {
                continue;
            };
            // A section can open with matching prose before its first speaker.
            // Cut at that line before clipping around the match or resolving dates.
            if range.byte_end < anchor.span.byte_end {
                let (end, _) = anchor
                    .text
                    .match_indices('\n')
                    .nth(range.line_end - anchor.span.line_start)
                    .expect("a speaker follows the prose in this chunk");
                let count = spans.partition_point(|&(_, stop)| stop <= end);
                if count == 0 {
                    continue;
                }
                let mut row = anchor.clone();
                row.text.truncate(end);
                row.span.line_end = range.line_end;
                row.span.byte_end = range.byte_end;
                prefix = Some(row);
                clipped = Highlights::Text(spans[..count].to_vec());
                matches = &clipped;
            }
            scope = Some(range);
        }
        // A field or heading stands alone, even when the user requests neighbors.
        let body = anchor.match_field.is_none() && matches!(matches, Highlights::Text(_));
        let Some(neighbors) = neighbors.as_mut().filter(|_| body) else {
            let anchor = prefix.as_ref().unwrap_or(anchor);
            passages.push(merge_neighbor_chunks(
                std::slice::from_ref(anchor),
                anchor,
                options,
                &mut budget,
                matches,
            ));
            continue;
        };
        if !neighbors.covered.contains(&anchor.ordinal) {
            passages.push(neighbors.merge(anchor, prefix, scope, options, &mut budget, matches)?);
        }
    }
    Ok(passages)
}

/// A page's neighbor query and the chunk ordinals already quoted.
struct Neighbors<'a> {
    statement: Statement<'a>,
    filters: Vec<Value>,
    radius: i64,
    covered: BTreeSet<i64>,
}

impl<'a> Neighbors<'a> {
    fn new(search: &PassageQuery<'a>) -> Result<Self, SearchError> {
        let mut filters = Vec::new();
        let mut sql = format!(
            "{CHUNK_ROWS} WHERE c.page_id = ? AND c.ordinal BETWEEN ? AND ? AND c.match_field IS NULL"
        );
        // The anchor has already satisfied the tag filter for this page.
        let same_page = Eligibility {
            tag: None,
            ..search.eligibility
        };
        same_page.append(&mut sql, &mut filters);
        sql.push_str(" ORDER BY c.ordinal");
        Ok(Self {
            statement: search.connection.prepare(&sql)?,
            filters,
            radius: i64::try_from(search.options.neighbors).unwrap_or(i64::MAX),
            covered: BTreeSet::new(),
        })
    }

    /// Stops at the first excluded chunk. Merging across a gap would
    /// report a source span containing ineligible text.
    fn merge(
        &mut self,
        anchor: &ChunkRow,
        prefix: Option<ChunkRow>,
        scope: Option<&SourceSpan>,
        options: &PassageSearchOptions,
        budget: &mut usize,
        matches: &Highlights,
    ) -> Result<Passage, SearchError> {
        let range = [
            Value::Integer(anchor.page_id),
            Value::Integer(anchor.ordinal.saturating_sub(self.radius)),
            Value::Integer(anchor.ordinal.saturating_add(self.radius)),
        ];
        let mut rows = self
            .statement
            .query_map(
                params_from_iter(range.iter().chain(&self.filters)),
                map_chunk_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(prefix) = prefix {
            let row = rows
                .iter_mut()
                .find(|row| row.ordinal == anchor.ordinal)
                .ok_or(SearchError::MissingDocument)?;
            *row = prefix;
        }
        let run = rows
            .chunk_by(|a, b| {
                a.ordinal.checked_add(1) == Some(b.ordinal)
                    && !self.covered.contains(&a.ordinal)
                    && !self.covered.contains(&b.ordinal)
                    && scope.is_none_or(|s| {
                        s.byte_start <= a.span.byte_start
                            && a.span.byte_end <= s.byte_end
                            && b.span.byte_end <= s.byte_end
                    })
            })
            .find(|group| group.iter().any(|row| row.ordinal == anchor.ordinal))
            .ok_or(SearchError::MissingDocument)?;
        self.covered.extend(run.iter().map(|row| row.ordinal));
        Ok(merge_neighbor_chunks(run, anchor, options, budget, matches))
    }
}

/// Merges overlapping lines while keeping the anchor's match and heading.
fn merge_neighbor_chunks(
    neighbors: &[ChunkRow],
    anchor: &ChunkRow,
    options: &PassageSearchOptions,
    budget: &mut usize,
    matches: &Highlights,
) -> Passage {
    let first = &neighbors[0];
    let last = &neighbors[neighbors.len() - 1];
    let (mut merged_text, mut matched, span, match_field) = match matches {
        Highlights::Heading(span, matched) => (
            anchor.heading.clone(),
            matched.clone(),
            *span,
            Some("heading".to_owned()),
        ),
        Highlights::Text(spans) => (
            first.text.clone(),
            match_anchor(&anchor.text, spans),
            SourceSpan {
                byte_end: last.span.byte_end,
                line_end: last.span.line_end,
                ..first.span
            },
            anchor.match_field.clone(),
        ),
    };
    let mut sections = Vec::new();
    let mut start = 0;
    for pair in neighbors.windows(2) {
        let previous = &pair[0];
        let next = &pair[1];
        if previous.span.byte_end == next.span.byte_start {
            // Two parts of the same long physical line.
            merged_text.push_str(&next.text);
        } else {
            if options.resolve_dates && previous.event_us != next.event_us {
                sections.push((start..merged_text.len(), previous.event_us));
                start = merged_text.len() + 1;
            }
            merged_text.push('\n');
            merged_text.push_str(fresh_lines(
                &next.text,
                next.span.line_start,
                previous.span.line_end,
            ));
        }
        if next.chunk_id == anchor.chunk_id {
            let base = merged_text.len() - next.text.len();
            matched = base + matched.start..base + matched.end;
        }
    }

    if options.resolve_dates {
        sections.push((start..merged_text.len(), last.event_us));
    }
    let mut visible = 0..merged_text.len();
    let mut clipped = None;
    if options.conversation {
        if let Some((cut, _)) = merged_text.char_indices().nth(*budget) {
            if matched.end <= cut {
                visible.end = cut;
            } else {
                let clip = clip_around(&merged_text, matched, *budget);
                clipped = Some(clip.text);
                matched = clip.anchor;
                visible = clip.source;
            }
            *budget = 0;
        } else {
            // Reserve the separator before any further excerpt.
            *budget = budget.saturating_sub(merged_text.chars().count() + 1);
        }
    }
    let resolved_dates = visible_dates(
        &merged_text,
        &visible,
        sections,
        anchor.page_event_us.or(anchor.created_us),
    );
    let text = clipped.unwrap_or_else(|| {
        merged_text.truncate(visible.end);
        merged_text
    });
    let event_at = anchor.event_us.or(anchor.page_event_us);
    let heading = anchor.heading_span.filter(|_| match_field.is_none());
    Passage {
        span,
        heading: heading.and_then(|_| parse_atx_heading(&anchor.heading).map(|(_, text)| text)),
        heading_line: heading.map(|span| span.line_start),
        event_date: event_at.and_then(format_date),
        event_at,
        text,
        anchor: matched,
        match_field,
        role: None,
        resolved_dates,
    }
}

/// Resolves intact phrases before clipping, keeping only fully visible dates.
fn visible_dates(
    text: &str,
    visible: &Range<usize>,
    sections: Vec<(Range<usize>, Option<i64>)>,
    page_date: Option<i64>,
) -> Vec<ResolvedDate> {
    let mut resolved = Vec::new();
    for (section, event) in sections {
        if section.start >= visible.end || visible.start >= section.end {
            continue;
        }
        let Some(timestamp) = event.or(page_date) else {
            continue;
        };
        let start = visible.start.max(section.start) - section.start;
        let end = visible.end.min(section.end) - section.start;
        // Each section has its own date limit. Deduplicate across sections
        // only after resolving the individual phrases.
        let mut dates = Vec::new();
        let window = start..end;
        resolve_relative_dates(&text[section], timestamp, &[window], &mut dates);
        for date in dates {
            if !resolved.contains(&date) {
                resolved.push(date);
            }
        }
    }
    resolved
}
