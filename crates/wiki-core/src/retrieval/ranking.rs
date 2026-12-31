//! Reciprocal rank fusion and selection of pages that cover the query.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::num::NonZeroU64;

use super::ChunkRow;
use super::PassageQuery;
use super::PassageSearchOptions;
use super::graph;
use super::lookup;
use super::terms;
use super::terms::SupportReport;
use super::trace::MAX_TRACED_PAGES;
use super::trace::PageTrace;
use crate::clock::MICROS_PER_DAY;
use crate::context::Context;
use crate::search::MatchPlan;
use crate::search::QueryMode;
use crate::search::SearchError;
use crate::temporal::TemporalIntent;

// A larger offset reduces the advantage of a high rank in a single channel.
const RRF_OFFSET: f64 = 60.0;

// Weights relative to the primary tokenizer at the same rank. Relative BM25
// and the preferred date window contribute at rank one, scaled by quality.
const WEIGHT_LEXICAL: f64 = 1.00;
const WEIGHT_STEMMED: f64 = 0.70;
const WEIGHT_RELATIVE_BM25: f64 = 0.65;
const WEIGHT_FACET: f64 = 0.35;
const WEIGHT_GRAPH: f64 = 0.30;
const WEIGHT_RECENCY: f64 = 0.20;

// Filtering and grouping can discard many chunks from a single page.
// Blended and faceted searches use a larger pool per channel.
const CANDIDATES_PER_PAGE: u64 = 6;
const MIN_CANDIDATES: u64 = 50;
const COMPOUND_CANDIDATES_PER_PAGE: u64 = 10;
const MIN_COMPOUND_CANDIDATES: u64 = 200;
const MIN_FACET_CANDIDATES: i64 = 40;

#[derive(Default)]
struct Candidate {
    rank_score: f64,
    relative_bm25: f64,
    facets: u32,
    // Either tokenizer matched the query itself, beyond individual facets.
    direct: bool,
    strict: bool,
    // Chunk admitted solely by `--adaptive-stem` missing-attribute fallback.
    porter_only: bool,
}

#[derive(Default)]
pub(super) struct Candidates {
    chunks: HashMap<i64, Candidate>,
    facet_expressions: Vec<String>,
    porter_rescue_expression: Option<String>,
    pub(super) mode_used: QueryMode,
}

impl Candidates {
    pub(super) fn collect(
        search: &PassageQuery<'_>,
        pages: NonZeroU64,
        context: Context<'_>,
    ) -> Result<Self, SearchError> {
        let plan = &search.plan;
        let options = search.options;
        let limit = candidate_limit(options, pages);
        let mut candidates = Self {
            mode_used: plan.primary_mode,
            ..Self::default()
        };
        // Searching the words of a date with --any would also match
        // unrelated days in the same month or year.
        if search.calendar {
            for id in lookup::calendar(search, limit)? {
                candidates.chunks.entry(id).or_default();
            }
            return Ok(candidates);
        }

        // Strict matches from either tokenizer stop a relaxed search.
        // Blending still runs the disjunction, keeping strict hits first.
        let mut hits = lookup::matches(search, &plan.primary, limit)?;
        if plan.primary_mode == QueryMode::All {
            for &(id, _) in hits.lexical.iter().chain(&hits.stemmed) {
                candidates.chunks.entry(id).or_default().strict = true;
            }
        }
        if let Some(fallback) = plan.fallback.as_deref()
            && (options.blend || candidates.chunks.is_empty())
        {
            candidates.mode_used = QueryMode::Any;
            let partial = lookup::matches(search, fallback, limit)?;
            append_distinct(&mut hits.lexical, partial.lexical);
            append_distinct(&mut hits.stemmed, partial.stemmed);
        }
        candidates.add_matches(&hits.lexical, WEIGHT_LEXICAL);
        candidates.add_matches(&hits.stemmed, WEIGHT_STEMMED);
        if options.facets && !search.subject.raw {
            candidates.add_facets(search, limit)?;
        }

        let related = graph::expand(search, &hits, context)?;
        for (index, id) in related.into_iter().enumerate() {
            candidates.chunks.entry(id).or_default().rank_score +=
                rank_score(WEIGHT_GRAPH, index + 1);
        }
        Ok(candidates)
    }

    pub(super) fn chunk_ids(&self) -> Vec<i64> {
        self.chunks.keys().copied().collect()
    }

    pub(super) fn is_porter_only(&self, id: i64) -> bool {
        self.chunks.get(&id).is_some_and(|chunk| chunk.porter_only)
    }

    /// Ranks the baseline candidate pool and freezes its scores, admission,
    /// normalization scale, and page order before any adaptive fallback runs.
    pub(super) fn rank_baseline<'a>(
        &mut self,
        search: &PassageQuery<'_>,
        rows: &'a [ChunkRow],
        support: Option<&SupportReport>,
        page_limit: usize,
        anchor_pool: usize,
    ) -> RankedBaseline<'a> {
        let options = search.options;
        let has_bounds = search.eligibility.version.has_bounds();
        let support_evaluated = support.is_some();
        let empty_support = SupportReport::default();
        let support = support.unwrap_or(&empty_support);
        if has_bounds {
            self.add_recency(rows);
        }
        let (chunks, baseline_scale) = self.score_chunks(
            rows,
            search.intent.as_ref(),
            options.min_score,
            &support.unsupported,
        );
        let mut pages = Vec::new();
        let mut positions = HashMap::new();
        let mut facets = 0;
        for chunk in chunks {
            let candidate = &self.chunks[&chunk.row.chunk_id];
            let chunk_supported = !support.unsupported.contains(&chunk.row.chunk_id);
            let index = positions.entry(chunk.row.page_id).or_insert_with(|| {
                pages.push(RankedPage {
                    chunks: Vec::new(),
                    strict: candidate.strict,
                    facets: 0,
                    porter_only: candidate.porter_only,
                    supported: false,
                    support_evaluated,
                    lead_relative_bm25: candidate.relative_bm25,
                });
                pages.len() - 1
            });
            let page = &mut pages[*index];
            page.strict |= candidate.strict;
            page.porter_only &= candidate.porter_only;
            page.supported |= chunk_supported;
            // Only the leading chunks count toward facet coverage. Keep the
            // rest so repeated citations of one heading cannot displace other hits.
            if page.chunks.len() < anchor_pool {
                page.facets |= candidate.facets;
                facets |= candidate.facets;
            }
            page.chunks.push(chunk);
        }
        if facets != 0 {
            prioritize_coverage(&mut pages, page_limit);
        }
        let total_ranked = pages.len();
        let overflow_trace =
            if options.capture_trace && pages.len() > page_limit && page_limit < MAX_TRACED_PAGES {
                pages[page_limit..pages.len().min(MAX_TRACED_PAGES)]
                    .iter()
                    .enumerate()
                    .map(|(offset, page)| overflow_page_trace(page, page_limit + offset + 1))
                    .collect()
            } else {
                Vec::new()
            };
        pages.truncate(page_limit);
        RankedBaseline {
            pages,
            total_ranked,
            overflow_trace,
            baseline_scale,
        }
    }

    /// Highlights the contributing facets and any direct match. Each facet
    /// is already a disjunction, as is the fallback for partial hits.
    pub(super) fn expression<'a>(&'a self, id: i64, plan: &'a MatchPlan) -> Cow<'a, str> {
        let chunk = &self.chunks[&id];
        if chunk.porter_only
            && let Some(expr) = self.porter_rescue_expression.as_deref()
        {
            return Cow::Borrowed(expr);
        }
        let query = if chunk.strict {
            &plan.primary
        } else {
            plan.fallback.as_ref().unwrap_or(&plan.primary)
        };
        if chunk.facets == 0 {
            return Cow::Borrowed(query);
        }
        let mut expressions = Vec::new();
        if chunk.direct {
            expressions.push(query.as_str());
        }
        for (i, facet) in self.facet_expressions.iter().enumerate() {
            if chunk.facets & (1 << i) != 0 {
                expressions.push(facet);
            }
        }
        Cow::Owned(expressions.join(" OR "))
    }

    fn add_matches(&mut self, hits: &[(i64, f64)], weight: f64) {
        let max = hits.iter().map(|&(_, bm25)| -bm25).fold(0.0, f64::max);
        for (index, &(id, bm25)) in hits.iter().enumerate() {
            let chunk = self.chunks.entry(id).or_default();
            chunk.direct = true;
            chunk.rank_score += rank_score(weight, index + 1);
            if max > 0.0 {
                chunk.relative_bm25 = chunk.relative_bm25.max(-bm25 / max);
            }
        }
    }

    fn add_facets(&mut self, search: &PassageQuery<'_>, limit: i64) -> Result<(), SearchError> {
        let expressions = terms::facets(search.subject.text, search.subject.prefix);
        if expressions.len() < 2 {
            return Ok(());
        }
        // Each facet gets half the usual pool, subject to a minimum and
        // the caller's overall limit per channel.
        let limit = (limit / 2).max(MIN_FACET_CANDIDATES).min(limit);
        for (index, expression) in expressions.iter().enumerate() {
            let mut hits = lookup::matches(search, expression, limit)?;
            append_distinct(&mut hits.lexical, hits.stemmed);
            for (rank, (id, _)) in hits.lexical.into_iter().enumerate() {
                let chunk = self.chunks.entry(id).or_default();
                chunk.facets |= 1 << index;
                chunk.rank_score += rank_score(WEIGHT_FACET, rank + 1);
            }
        }
        self.facet_expressions = expressions;
        Ok(())
    }

    fn add_recency(&mut self, rows: &[ChunkRow]) {
        let mut dated: Vec<_> = rows
            .iter()
            .filter_map(|row| Some((row.timestamp()?, row.chunk_id)))
            .collect();
        dated.sort_unstable_by_key(|&(timestamp, _)| Reverse(timestamp));
        // Tied timestamps share one rank.
        let mut rank = 1;
        for group in dated.chunk_by(|a, b| a.0 == b.0) {
            for &(_, id) in group {
                self.chunks.entry(id).or_default().rank_score += rank_score(WEIGHT_RECENCY, rank);
            }
            rank += group.len();
        }
    }

    fn score_chunks<'a>(
        &self,
        rows: &'a [ChunkRow],
        intent: Option<&TemporalIntent>,
        min_score: Option<f64>,
        unsupported: &std::collections::HashSet<i64>,
    ) -> (Vec<ScoredChunk<'a>>, f64) {
        const UNSUPPORTED_FACTOR: f64 = 0.62;

        let mut scores = Vec::with_capacity(rows.len());
        let mut best_strict = 0.0_f64;
        let mut best_other = 0.0_f64;
        for row in rows {
            let chunk = &self.chunks[&row.chunk_id];
            let mut score =
                chunk.rank_score + rank_score(WEIGHT_RELATIVE_BM25 * chunk.relative_bm25, 1);
            if let (Some(intent), Some(timestamp)) = (intent, row.timestamp()) {
                score += rank_score(date_weight(intent, timestamp, chunk.direct), 1);
            }

            if chunk.strict {
                best_strict = best_strict.max(score);
            } else {
                best_other = best_other.max(score);
            }

            // An unsupported match still sets the scale for normalization.
            if unsupported.contains(&row.chunk_id) {
                score *= UNSUPPORTED_FACTOR;
            }
            scores.push((score, chunk.strict, row));
        }

        // Start strict scores above the strongest partial or linked result.
        let max_score = best_strict + best_other;
        let mut scored: Vec<_> = scores
            .into_iter()
            .filter_map(|(score, strict, row)| {
                let score = if strict { best_other + score } else { score };
                let normalized = if max_score > 0.0 {
                    score / max_score
                } else {
                    0.0
                };
                min_score
                    .is_none_or(|floor| normalized >= floor)
                    .then_some(ScoredChunk {
                        row,
                        score,
                        normalized,
                    })
            })
            .collect();
        scored.sort_by(|left, right| {
            right
                .score
                .total_cmp(&left.score)
                .then_with(|| left.row.path.cmp(&right.row.path))
                .then_with(|| left.row.ordinal.cmp(&right.row.ordinal))
        });
        (scored, max_score)
    }
}

/// True when an `OnDate` query already has at least one direct, exact-supported
/// surviving chunk strictly inside the named date interval.
pub(super) fn protects_date(
    baseline: &[RankedPage<'_>],
    candidates: &Candidates,
    intent: Option<&TemporalIntent>,
    support: Option<&SupportReport>,
) -> bool {
    let (
        Some(TemporalIntent::OnDate {
            day_start_us,
            day_end_us,
        }),
        Some(report),
    ) = (intent, support)
    else {
        return false;
    };
    baseline.iter().flat_map(|page| &page.chunks).any(|hit| {
        let row = hit.row;
        candidates.chunks[&row.chunk_id].direct
            && !report.unsupported.contains(&row.chunk_id)
            && row
                .timestamp()
                .is_some_and(|ts| (*day_start_us..=*day_end_us).contains(&ts))
    })
}

/// Builds the single Porter MATCH expression required for `--adaptive-stem`
/// fallback, honoring the executed query mode and missing-attribute invariant.
pub(super) fn rescue_expression(
    search: &PassageQuery<'_>,
    mode: QueryMode,
    weights: &terms::Weights,
) -> Option<String> {
    if !search.is_adaptive_stem() || search.calendar {
        return None;
    }
    let missing = weights.missing_expression()?;
    match mode {
        QueryMode::Any => Some(missing),
        QueryMode::All if !search.subject.prefix => {
            Some(format!("({}) AND ({missing})", search.plan.primary))
        }
        QueryMode::All | QueryMode::Relaxed => None,
    }
}

/// Ranks novel Porter-rescued chunks in their own pool against the frozen
/// baseline scale and returns up to `spare` pages to append after baseline hits.
pub(super) fn rank_rescue<'a>(
    search: &PassageQuery<'_>,
    hits: &[(i64, f64)],
    rows: &'a [ChunkRow],
    expr: String,
    baseline_scale: f64,
    spare: usize,
) -> (Candidates, Vec<RankedPage<'a>>, usize) {
    let mut rescue = Candidates::default();
    rescue.add_matches(hits, WEIGHT_STEMMED);
    for candidate in rescue.chunks.values_mut() {
        candidate.porter_only = true;
    }
    rescue.porter_rescue_expression = Some(expr);
    if search.eligibility.version.has_bounds() {
        rescue.add_recency(rows);
    }

    let mut scores = Vec::with_capacity(rows.len());
    let mut rescue_peak = 0.0_f64;
    for row in rows {
        let chunk = &rescue.chunks[&row.chunk_id];
        let mut score =
            chunk.rank_score + rank_score(WEIGHT_RELATIVE_BM25 * chunk.relative_bm25, 1);
        if let (Some(intent), Some(timestamp)) = (search.intent.as_ref(), row.timestamp()) {
            score += rank_score(date_weight(intent, timestamp, chunk.direct), 1);
        }
        rescue_peak = rescue_peak.max(score);
        scores.push((score, row));
    }

    let mut scored: Vec<_> = scores
        .into_iter()
        .filter_map(|(score, row)| {
            let normalized = rescue_normalized(score, baseline_scale, rescue_peak);
            search
                .options
                .min_score
                .is_none_or(|floor| normalized >= floor)
                .then_some(ScoredChunk {
                    row,
                    score,
                    normalized,
                })
        })
        .collect();
    scored.sort_by(|left, right| {
        right
            .score
            .total_cmp(&left.score)
            .then_with(|| left.row.path.cmp(&right.row.path))
            .then_with(|| left.row.ordinal.cmp(&right.row.ordinal))
    });

    let mut pages = Vec::new();
    let mut positions = HashMap::new();
    for chunk in scored {
        let candidate = &rescue.chunks[&chunk.row.chunk_id];
        let index = positions.entry(chunk.row.page_id).or_insert_with(|| {
            pages.push(RankedPage {
                chunks: Vec::new(),
                strict: false,
                facets: 0,
                porter_only: true,
                supported: false,
                support_evaluated: false,
                lead_relative_bm25: candidate.relative_bm25,
            });
            pages.len() - 1
        });
        pages[*index].chunks.push(chunk);
    }
    let total_novel = pages.len();
    pages.truncate(spare);
    (rescue, pages, total_novel)
}

fn rescue_normalized(score: f64, baseline_scale: f64, rescue_peak: f64) -> f64 {
    let scale = baseline_scale.max(rescue_peak);
    if scale > 0.0 { score / scale } else { 0.0 }
}

pub(super) fn candidate_limit(options: &PassageSearchOptions, pages: NonZeroU64) -> i64 {
    let limit = if let Some(limit) = options.candidates {
        limit.get()
    } else {
        let (per_page, minimum) = if options.facets || options.blend {
            (COMPOUND_CANDIDATES_PER_PAGE, MIN_COMPOUND_CANDIDATES)
        } else {
            (CANDIDATES_PER_PAGE, MIN_CANDIDATES)
        };
        pages.get().saturating_mul(per_page).max(minimum)
    };
    i64::try_from(limit).unwrap_or(i64::MAX)
}

fn append_distinct(hits: &mut Vec<(i64, f64)>, other: Vec<(i64, f64)>) {
    if other.is_empty() {
        return;
    }
    let first: BTreeSet<_> = hits.iter().map(|&(id, _)| id).collect();
    hits.extend(other.into_iter().filter(|(id, _)| !first.contains(id)));
}

/// Ranks start at one in each channel.
fn rank_score(weight: f64, rank: usize) -> f64 {
    weight / (RRF_OFFSET + f64::from(u32::try_from(rank).unwrap_or(u32::MAX)))
}

/// A calendar window changes rank within the eligible results. A hit
/// on the subject can earn more than a related or calendar-only hit.
fn date_weight(intent: &TemporalIntent, timestamp: i64, direct: bool) -> f64 {
    const ON_DATE_DIRECT: f64 = 0.90;
    const ON_DATE_OTHER: f64 = 0.60;
    const ADJACENT_DAY: f64 = 0.20;
    const AFTER: f64 = 0.35;
    const BETWEEN_DIRECT: f64 = 0.55;
    const BETWEEN_OTHER: f64 = 0.35;
    const RELATIVE_DIRECT: f64 = 0.40;

    match *intent {
        TemporalIntent::OnDate {
            day_start_us: start,
            day_end_us: end,
        } => {
            if (start..=end).contains(&timestamp) {
                if direct {
                    ON_DATE_DIRECT
                } else {
                    ON_DATE_OTHER
                }
            } else if (start.saturating_sub(MICROS_PER_DAY)..=end.saturating_add(MICROS_PER_DAY))
                .contains(&timestamp)
            {
                ADJACENT_DAY
            } else {
                0.0
            }
        }
        TemporalIntent::After { start_us } if timestamp >= start_us => AFTER,
        TemporalIntent::Between { start_us, end_us }
            if (start_us..=end_us).contains(&timestamp) =>
        {
            if direct {
                BETWEEN_DIRECT
            } else {
                BETWEEN_OTHER
            }
        }
        TemporalIntent::RelativeWindow {
            rank_start_us,
            end_us,
            ..
        } if direct && (rank_start_us..=end_us).contains(&timestamp) => RELATIVE_DIRECT,
        _ => 0.0,
    }
}

pub(super) struct ScoredChunk<'a> {
    pub(super) row: &'a ChunkRow,
    pub(super) score: f64,
    pub(super) normalized: f64,
}

pub(super) struct RankedPage<'a> {
    pub(super) chunks: Vec<ScoredChunk<'a>>,
    pub(super) strict: bool,
    facets: u32,
    pub(super) porter_only: bool,
    pub(super) supported: bool,
    pub(super) support_evaluated: bool,
    pub(super) lead_relative_bm25: f64,
}

impl RankedPage<'_> {
    // Prefer pages that cover uncovered facets of a multi-clause question.
    fn facet_score(&self, covered: u32) -> f64 {
        const NEW_FACET_BONUS: f64 = 0.25;
        const EXTRA_FACET_BONUS: f64 = 0.08;

        let new = (self.facets & !covered).count_ones();
        let extra = self.facets.count_ones().saturating_sub(1);
        self.chunks[0].normalized
            + f64::from(new) * NEW_FACET_BONUS
            + f64::from(extra) * EXTRA_FACET_BONUS
    }

    pub(super) fn timestamp(&self) -> Option<i64> {
        self.chunks[0].row.timestamp()
    }

    pub(super) fn traced_attribute_supported(&self) -> Option<bool> {
        (self.support_evaluated && !self.porter_only).then_some(self.supported)
    }
}

pub(super) struct RankedBaseline<'a> {
    pub(super) pages: Vec<RankedPage<'a>>,
    pub(super) total_ranked: usize,
    pub(super) overflow_trace: Vec<PageTrace>,
    pub(super) baseline_scale: f64,
}

fn overflow_page_trace(page: &RankedPage<'_>, rank: usize) -> PageTrace {
    let first = page.chunks[0].row;
    PageTrace {
        path: first.path.clone(),
        rank,
        score: page.chunks[0].score,
        normalized_score: page.chunks[0].normalized,
        selected: false,
        budget_active: false,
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
        porter_only: Some(page.porter_only),
        lead_relative_bm25: Some(page.lead_relative_bm25),
        timestamp_us: page.timestamp(),
        strict: Some(page.strict),
        attribute_supported: page.traced_attribute_supported(),
        porter_fallback: None,
        final_window_digest: None,
    }
}

/// All remaining pages compete for each slot. A new facet loses its
/// novelty bonus as soon as a selected page covers it.
fn prioritize_coverage(pages: &mut [RankedPage<'_>], limit: usize) {
    let mut covered = 0;
    for start in 0..limit.min(pages.len()) {
        let best = (start..pages.len())
            .max_by(|&left, &right| {
                let a = &pages[left];
                let b = &pages[right];
                a.strict
                    .cmp(&b.strict)
                    .then_with(|| a.facet_score(covered).total_cmp(&b.facet_score(covered)))
                    .then_with(|| a.chunks[0].score.total_cmp(&b.chunks[0].score))
                    .then_with(|| b.chunks[0].row.path.cmp(&a.chunks[0].row.path))
            })
            .expect("at least one page remains");
        pages.swap(start, best);
        covered |= pages[start].facets;
    }
}
