//! Passage search and maps over the optional retrieval index.

mod graph;
mod lookup;
mod maps;
mod passages;
mod ranking;
mod terms;
mod trace;

use std::collections::BTreeSet;
use std::collections::HashSet;
use std::num::NonZeroU64;
use std::num::NonZeroUsize;
use std::path::Path;
use std::time::Instant;

use rusqlite::Connection;
use rusqlite::params_from_iter;
use rusqlite::types::Value;

use self::ranking::Candidates;
use crate::context::Context;
use crate::evidence::EvidenceHit;
use crate::evidence::PageMeta;
use crate::evidence::SourceSpan;
use crate::name;
use crate::notice::Notice;
use crate::relative::RelativePath;
pub use crate::retrieval::maps::EntityMention;
pub use crate::retrieval::maps::EntitySummary;
pub use crate::retrieval::maps::TopicSummary;
pub use crate::retrieval::maps::map_entities;
pub use crate::retrieval::maps::map_topics;
pub use crate::retrieval::trace::PageTrace;
pub use crate::retrieval::trace::PhaseTimingsMs;
pub use crate::retrieval::trace::PorterFallbackTrace;
pub use crate::retrieval::trace::SearchTrace;
pub use crate::retrieval::trace::SelectTimingsMs;
pub use crate::retrieval::trace::SelectionStats;
pub use crate::retrieval::trace::StemTrace;
use crate::retrieval_index;
use crate::retrieval_index::RetrievalBuildStats;
use crate::run::Run;
use crate::search::DEFAULT_LIMIT;
use crate::search::EvidenceReport;
use crate::search::MatchPlan;
use crate::search::Query;
use crate::search::QueryMode;
use crate::search::SearchError;
use crate::search::append_scope_filter;
use crate::search::map_passage_query_error;
use crate::search::quoted;
use crate::settings::Settings;
use crate::temporal::TemporalIntent;
use crate::temporal::TemporalMode;
use crate::temporal::TemporalQuery;
use crate::temporal::TimeFilter;
use crate::temporal::extract_temporal_intent;
use crate::temporal::format_date;
use crate::walk::Listing;

/// Maximum graph depth for passage search.
pub const MAX_HOPS: u8 = 2;

/// Default excerpt budget in characters per page.
pub const DEFAULT_TURN_BUDGET: usize = 4_000;

// Leave room for filters and other bindings below SQLite's parameter limit.
const CHUNK_ID_BATCH: usize = 500;

const CHUNKS_FTS: &str = "notes_chunks_fts";
const PORTER_FTS: &str = "notes_porter_fts";

// The seed and fanout limits apply per hop. The node cap covers the whole walk.
const DEFAULT_GRAPH_SEEDS: usize = 8;
const DEFAULT_GRAPH_FANOUT: usize = 8;
const DEFAULT_GRAPH_MAX_NODES: usize = 64;

/// Limits on following links and shared entity mentions from matching chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpansionOptions {
    /// Maximum hop depth, capped at [`MAX_HOPS`].
    pub hops: u8,
    /// Maximum starting chunks per hop, initially drawn from both tokenizers.
    pub seeds: usize,
    /// Maximum neighbors retained for each chunk.
    pub fanout: usize,
    /// Maximum distinct chunks visited, including the starting chunks.
    pub max_nodes: usize,
    /// Follow shared entity mentions, enabling at least one hop.
    pub entities: bool,
}

impl Default for ExpansionOptions {
    fn default() -> Self {
        Self {
            hops: 0,
            seeds: DEFAULT_GRAPH_SEEDS,
            fanout: DEFAULT_GRAPH_FANOUT,
            max_nodes: DEFAULT_GRAPH_MAX_NODES,
            entities: false,
        }
    }
}

/// Date and revision filters for eligible passages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VersionFilter {
    /// Event-time range (`--after` / `--before`).
    pub time: TimeFilter,
    /// Latest time a page or version can be known, in UTC microseconds.
    pub as_of: Option<i64>,
    /// Earliest modification or recording time, in UTC microseconds.
    pub changed_since: Option<i64>,
    /// Exclude versions explicitly superseded within the active `--as-of` snapshot.
    pub current_only: bool,
}

impl VersionFilter {
    fn has_bounds(self) -> bool {
        !self.time.is_empty() || self.as_of.is_some() || self.changed_since.is_some()
    }

    // A version cutoff also applies to individually dated turns and sections.
    fn includes_event(self, event: Option<i64>) -> bool {
        self.time.matches(event)
            && self
                .as_of
                .is_none_or(|cutoff| event.is_some_and(|date| date <= cutoff))
    }
}

/// Presentation order for hits selected by relevance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ResultOrder {
    /// Highest fused relevance score first (default).
    #[default]
    Relevance,
    /// Earliest event first, with undated hits last.
    Chronological,
    /// Use the query's wording to choose chronological order for timelines
    /// and state changes. Keep relevance order for direct recall.
    Adaptive,
}

/// Options controlling passage retrieval in [`search_passages`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PassageSearchOptions {
    /// Multi-term query combination mode (`All`, `Relaxed`, `Any`).
    pub mode: QueryMode,
    /// Internal candidate pool size per retrieval channel.
    pub candidates: Option<NonZeroU64>,
    /// Maximum distinct passages retained per page.
    pub passages: Option<NonZeroUsize>,
    /// Number of adjacent chunks to merge on each side of a hit.
    pub neighbors: usize,
    /// Enable secondary Porter-stemmed FTS5 channel (`notes_porter_fts`).
    pub stem: bool,
    /// Enable exact-first adaptive Porter fallback for sparse focused
    /// conversation queries (mutually exclusive with `stem`).
    pub adaptive_stem: bool,
    /// Minimum normalized fused score in `[0.0, 1.0]`.
    pub min_score: Option<f64>,
    /// Temporal and revision-chain predicates.
    pub version: VersionFilter,
    /// Bounded graph expansion settings.
    pub expansion: ExpansionOptions,
    /// Optional immutable snapshot ID (`--snapshot <ID>`) bypassing filesystem walks.
    pub snapshot: Option<String>,
    /// Rank matches for all terms first, then fill remaining slots with
    /// matches for any term.
    pub blend: bool,
    /// Split compound queries and prefer pages covering distinct parts.
    pub facets: bool,
    /// Reconstruct speaker turns around matches in dialogue.
    pub conversation: bool,
    /// Maximum excerpt characters per page in conversation mode (defaults to [`DEFAULT_TURN_BUDGET`]).
    pub turn_budget: Option<NonZeroUsize>,
    /// Presentation order after ranking and applying output limits.
    pub order: ResultOrder,
    /// Resolve relative dates such as `yesterday` against each passage's timestamp.
    pub resolve_dates: bool,
    /// Extract explicit cutoffs such as `as of <date>` from the query.
    pub auto_as_of: bool,
    /// Weight terms by rarity and clip long turns around their matches.
    pub focused: bool,
    /// Optional query reference timestamp (`--reference-date`) in UTC microseconds.
    pub reference_date: Option<i64>,
    /// Infer historical cutoffs and date preferences from the query.
    pub temporal_intent: bool,
    /// Strictly restrict closed date ranges (`from X to Y`, `between X and Y`)
    /// to matching sessions (implies `temporal_intent`), and redistribute spare
    /// `context_budget` up to 3x `turn_budget` per page on narrowed ranges.
    pub event_window: bool,
    /// Downweight chunks missing the requested attribute terms.
    pub support_aware: bool,
    /// Include chronological outlines for ordering and summary queries.
    pub outline: bool,
    /// Excerpt characters to share by relevance across pages in conversation mode.
    pub context_budget: Option<NonZeroUsize>,
    /// Redistribute spare `context_budget` across matched pages up to 2x
    /// `turn_budget` per page (bounded by `context_budget / matched_pages`).
    pub expand_budget: bool,
    /// Locate the first hit's matching text so a byte limit can clip around it.
    pub anchor_first: bool,
    /// Populate [`EvidenceReport::trace`] with structured retrieval diagnostics.
    pub capture_trace: bool,
}

/// Rebuilds the live passage index and optionally saves an immutable snapshot.
///
/// The index includes structural links and anchors. `include_porter` adds
/// the stemmed full-text index.
///
/// # Errors
///
/// Returns [`SearchError`] if settings are invalid, reading the wiki or
/// writing the index fails, or the operation is interrupted.
pub fn rebuild_retrieval(
    listing: &mut Listing<'_>,
    settings: &Settings,
    include_porter: bool,
    write_snapshot: bool,
    context: Context<'_>,
) -> Run<RetrievalBuildStats, SearchError> {
    Run::collect(|notices| {
        settings.validate().map_err(SearchError::Settings)?;
        let tree = listing.timed_walk(&RelativePath::root(), context, notices)?;
        retrieval_index::rebuild(
            listing.root(),
            &tree.markdown_pages(),
            settings.timestamp().map_err(SearchError::Settings)?,
            include_porter,
            write_snapshot,
            context,
            notices,
        )
    })
}

/// Finds passages and ranks their pages by relevance.
///
/// Direct, stemmed and related matches share one index snapshot and the
/// same filters. Reciprocal rank fusion combines their relevance scores.
/// Apply [`order_hits`] after fitting the result to any output budget.
///
/// # Errors
///
/// Returns [`SearchError`] if settings, scope or query are invalid, reading
/// the wiki or accessing the index fails, or the operation is interrupted.
enum Attempt<T> {
    Complete(T),
    NeedsPorter,
}

/// Runs a passage search over the live index or a saved snapshot.
pub fn search_passages(
    listing: &mut Listing<'_>,
    settings: &Settings,
    query: &Query<'_>,
    name: &str,
    limit: Option<NonZeroU64>,
    options: &PassageSearchOptions,
    context: Context<'_>,
) -> Run<EvidenceReport, SearchError> {
    Run::collect(|notices| {
        settings.validate().map_err(SearchError::Settings)?;
        let mode = if options.blend && options.mode == QueryMode::All && !query.raw {
            QueryMode::Relaxed
        } else {
            options.mode
        };
        let (version, temporal, event_window_applied) = effective_version(query, options);
        // A tag restricts the whole page independently of the matching field.
        let subject = Query {
            text: temporal.terms.as_deref().unwrap_or(query.text),
            tag: None,
            ..*query
        };
        let plan = MatchPlan::new(&subject, mode)?;
        let effective_limit = limit.unwrap_or(DEFAULT_LIMIT);
        let calendar =
            temporal.terms.is_none() && (temporal.intent.is_some() || temporal.as_of.is_some());

        if let Some(id) = options.snapshot.as_deref() {
            let t_open = options.capture_trace.then(Instant::now);
            let connection = retrieval_index::open_snapshot(listing.root(), id, context)?;
            let scope = snapshot_scope(&connection, name)?;
            let open_refresh_ms = t_open.map(|t| t.elapsed().as_secs_f64() * 1000.0);
            let search = PassageQuery::new(
                &connection,
                Eligibility {
                    scope: &scope,
                    version,
                    tag: query.tag,
                },
                options,
                subject,
                plan,
                temporal.intent,
                event_window_applied,
                calendar,
            )?;
            let Attempt::Complete(mut report) =
                search.execute(listing.root(), query.text, effective_limit, false, context)?
            else {
                unreachable!("snapshots never request Porter rebuild");
            };
            if let Some(trace) = report.trace.as_mut() {
                trace.timings_ms.open_refresh_ms = open_refresh_ms;
            }
            return Ok(report);
        }

        // First attempt: build notes_porter_fts eagerly only for explicit --stem.
        // For --adaptive-stem, if a missing attribute requires Porter on a cold
        // index, drop this provisional read entirely and replay once on a fresh
        // single pinned generation with Porter populated.
        let mut attempt_notices = Vec::new();
        let first = {
            let t_open = options.capture_trace.then(Instant::now);
            let opened = open_index(
                listing,
                settings,
                name,
                options.stem,
                context,
                &mut attempt_notices,
            );
            let (connection, scope) = match opened {
                Ok(pair) => pair,
                Err(err) => {
                    notices.extend(attempt_notices);
                    return Err(err);
                }
            };
            let open_refresh_ms = t_open.map(|t| t.elapsed().as_secs_f64() * 1000.0);
            let search = PassageQuery::new(
                &connection,
                Eligibility {
                    scope: &scope,
                    version,
                    tag: query.tag,
                },
                options,
                subject,
                plan,
                temporal.intent,
                event_window_applied,
                calendar,
            );
            let search = match search {
                Ok(s) => s,
                Err(err) => {
                    notices.extend(attempt_notices);
                    return Err(err);
                }
            };
            let outcome = search.execute(
                listing.root(),
                query.text,
                effective_limit,
                !options.stem,
                context,
            );
            match outcome {
                Ok(Attempt::Complete(mut report)) => {
                    if let Some(trace) = report.trace.as_mut() {
                        trace.timings_ms.open_refresh_ms = open_refresh_ms;
                    }
                    Attempt::Complete(report)
                }
                Ok(Attempt::NeedsPorter) => Attempt::NeedsPorter,
                Err(err) => {
                    notices.extend(attempt_notices);
                    return Err(err);
                }
            }
        };

        match first {
            Attempt::Complete(report) => {
                notices.extend(attempt_notices);
                Ok(report)
            }
            Attempt::NeedsPorter => {
                attempt_notices.clear();
                listing.refresh();
                let t_open = options.capture_trace.then(Instant::now);
                let (connection, scope) =
                    open_index(listing, settings, name, true, context, notices)?;
                let open_refresh_ms = t_open.map(|t| t.elapsed().as_secs_f64() * 1000.0);
                let subject = Query {
                    text: temporal.terms.as_deref().unwrap_or(query.text),
                    tag: None,
                    ..*query
                };
                let plan = MatchPlan::new(&subject, mode)?;
                let search = PassageQuery::new(
                    &connection,
                    Eligibility {
                        scope: &scope,
                        version,
                        tag: query.tag,
                    },
                    options,
                    subject,
                    plan,
                    temporal.intent,
                    event_window_applied,
                    calendar,
                )?;
                let Attempt::Complete(mut report) =
                    search.execute(listing.root(), query.text, effective_limit, false, context)?
                else {
                    unreachable!("replay forbids further Porter retries");
                };
                if let Some(trace) = report.trace.as_mut() {
                    trace.timings_ms.open_refresh_ms = open_refresh_ms;
                }
                Ok(report)
            }
        }
    })
}

/// Restores dialogue order after selecting by relevance.
///
/// Chronological output sorts passages within each page, then pages by
/// their first date.
pub fn order_hits(hits: &mut [EvidenceHit], chronological: bool) {
    if !chronological {
        for hit in hits {
            if hit.passages.iter().any(|p| p.role.is_some()) {
                hit.passages.sort_by_key(|p| p.span.byte_start);
            }
        }
        return;
    }
    for hit in &mut *hits {
        let page_date = hit.meta.timestamp();
        hit.passages.sort_by_key(|p| {
            let date = p.event_at.or(page_date);
            (date.is_none(), date, p.span.byte_start)
        });
    }
    let key = |hit: &EvidenceHit| {
        let date = hit
            .passages
            .first()
            .and_then(|p| p.event_at)
            .or(hit.meta.timestamp());
        (date.is_none(), date)
    };
    hits.sort_by(|a, b| key(a).cmp(&key(b)).then_with(|| a.path.cmp(&b.path)));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StemPolicy {
    Off,
    Global,
    Adaptive,
}

struct PassageQuery<'a> {
    connection: &'a Connection,
    eligibility: Eligibility<'a>,
    use_porter: bool,
    stem_policy: StemPolicy,
    stem_skip_reason: Option<&'static str>,
    options: &'a PassageSearchOptions,
    subject: Query<'a>,
    plan: MatchPlan,
    intent: Option<TemporalIntent>,
    event_window_applied: bool,
    calendar: bool,
}

impl<'a> PassageQuery<'a> {
    #[expect(
        clippy::too_many_arguments,
        reason = "internal constructor bundling pinned connection and parsed query inputs"
    )]
    fn new(
        connection: &'a Connection,
        eligibility: Eligibility<'a>,
        options: &'a PassageSearchOptions,
        subject: Query<'a>,
        plan: MatchPlan,
        intent: Option<TemporalIntent>,
        event_window_applied: bool,
        calendar: bool,
    ) -> Result<Self, SearchError> {
        let porter_ready = options.stem && retrieval_index::is_porter_enabled(connection)?;
        let (stem_policy, stem_skip_reason): (StemPolicy, Option<&'static str>) =
            if !options.stem && !options.adaptive_stem {
                (StemPolicy::Off, None)
            } else if options.stem {
                if porter_ready {
                    (StemPolicy::Global, None)
                } else {
                    (StemPolicy::Off, Some("porter_unavailable"))
                }
            } else if !options.focused || !options.conversation {
                (StemPolicy::Off, Some("non_focused"))
            } else if subject.raw {
                (StemPolicy::Off, Some("raw_query"))
            } else if options.snapshot.is_some() {
                (StemPolicy::Off, Some("snapshot"))
            } else {
                (StemPolicy::Adaptive, None)
            };
        Ok(Self {
            connection,
            eligibility,
            use_porter: stem_policy == StemPolicy::Global,
            stem_policy,
            stem_skip_reason,
            options,
            subject,
            plan,
            intent,
            event_window_applied,
            calendar,
        })
    }

    fn execute(
        &self,
        root: &Path,
        original_query: &str,
        limit: NonZeroU64,
        allow_porter_retry: bool,
        context: Context<'_>,
    ) -> Result<Attempt<EvidenceReport>, SearchError> {
        let capture = self.options.capture_trace;
        let t_total = capture.then(Instant::now);
        let t_collect = t_total;
        let mut candidates = Candidates::collect(self, limit, context)?;
        let collect_ms = t_collect.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
        let ids = candidates.chunk_ids();
        let mut report = EvidenceReport {
            hits: Vec::new(),
            candidates: ids.len(),
            mode_used: candidates.mode_used,
            order_chronologically: false,
            trace: None,
        };
        let intent_kind = if capture {
            self.intent.as_ref().map(|intent| match intent {
                TemporalIntent::OnDate { .. } => "on_date",
                TemporalIntent::Between { .. } => "between",
                TemporalIntent::After { .. } => "after",
                TemporalIntent::RelativeWindow { .. } => "relative_window",
            })
        } else {
            None
        };
        let base_budget = self
            .options
            .turn_budget
            .map_or(DEFAULT_TURN_BUDGET, NonZeroUsize::get);
        let adaptive_stem = self.stem_policy == StemPolicy::Adaptive;
        let page_limit = usize::try_from(limit.get()).unwrap_or(usize::MAX);
        let mut stem_trace = capture.then(|| StemTrace {
            policy: match self.stem_policy {
                StemPolicy::Off => "off",
                StemPolicy::Global => "global",
                StemPolicy::Adaptive => "adaptive",
            }
            .to_owned(),
            skip_reason: self.stem_skip_reason.map(str::to_owned),
            ..StemTrace::default()
        });
        if ids.is_empty() && !adaptive_stem {
            if capture {
                report.trace = Some(SearchTrace {
                    schema_version: 1,
                    search_id: None,
                    status: "ok".to_owned(),
                    query: original_query.to_owned(),
                    mode_used: report.mode_used.as_str().to_owned(),
                    temporal_intent: intent_kind.map(str::to_owned),
                    event_window_applied: self.event_window_applied,
                    budget_active: self.options.conversation,
                    turn_budget_base: base_budget,
                    turn_budget_effective: base_budget,
                    context_budget: self.options.context_budget.map(NonZeroUsize::get),
                    budget_expansion_reason: "none".to_owned(),
                    candidates_chunks: 0,
                    ranked_pages: 0,
                    observed_rank_depth: 0,
                    ranked_pages_truncated: false,
                    selected_pages: 0,
                    rendered_pages: None,
                    rendered_truncated: None,
                    top_ranked_pages: Vec::new(),
                    timings_ms: PhaseTimingsMs {
                        collect_ms,
                        total_ms: t_total.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0),
                        ..PhaseTimingsMs::default()
                    },
                    stem: stem_trace.map(Box::new),
                    page_limit: Some(page_limit),
                });
            }
            return Ok(Attempt::Complete(report));
        }

        let t_load = capture.then(Instant::now);
        let exact_rows = if ids.is_empty() {
            Vec::new()
        } else {
            load_chunks_by_ids(self.connection, &ids)?
        };
        let mut load_ms = t_load.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);

        // Raw expressions can restrict or exclude fields. Only the indexed
        // passages are known to satisfy them. Snapshots never read live text.
        let options = self.options;
        let live_dialogue = options.conversation && !self.subject.raw && options.snapshot.is_none();
        let check_support = options.support_aware
            && !self.subject.raw
            && !matches!(self.intent, Some(TemporalIntent::OnDate { .. }));
        let need_on_date_support =
            adaptive_stem && matches!(self.intent, Some(TemporalIntent::OnDate { .. }));
        let t_weights = capture.then(Instant::now);
        let words = if !self.calendar && (live_dialogue || check_support) {
            terms::content_words(self.subject.text, self.subject.prefix)
        } else {
            Vec::new()
        };
        let (weights, literals) = if (options.focused || options.support_aware) && !words.is_empty()
        {
            let weights = terms::Weights::from_index(self.connection, words, self.tables())?;
            (weights, Vec::new())
        } else {
            (terms::Weights::default(), terms::literal_terms(words))
        };
        let weights_ms = t_weights.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);

        let limits = passages::Limits::new(options);
        let exact_support = if (check_support || need_on_date_support)
            && !weights.is_empty()
            && !exact_rows.is_empty()
        {
            Some(weights.attribute_support(
                self.connection,
                &exact_rows,
                self.eligibility.version,
            )?)
        } else {
            None
        };
        let baseline_support = check_support.then_some(exact_support.as_ref()).flatten();

        // Freeze baseline ranking, scores, normalization denominator, and page order
        // before considering any adaptive Porter fallback.
        let t_rank = capture.then(Instant::now);
        let baseline = if exact_rows.is_empty() {
            ranking::RankedBaseline {
                pages: Vec::new(),
                total_ranked: 0,
                overflow_trace: Vec::new(),
                baseline_scale: 0.0,
            }
        } else {
            candidates.rank_baseline(
                self,
                &exact_rows,
                baseline_support,
                page_limit,
                limits.anchor_pool,
            )
        };
        let rank_ms = t_rank.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);

        // Adaptive Porter fallback runs only when a complete ASCII attribute had
        // zero exact postings, free result slots remain after baseline ranking,
        // and no direct exact-supported hit already satisfies an OnDate interval.
        let mut rescue_rows: Vec<ChunkRow> = Vec::new();
        let mut rescue_hits: Vec<(i64, f64)> = Vec::new();
        let mut rescue_expr_used: Option<String> = None;
        let spare = page_limit.saturating_sub(baseline.pages.len());
        if adaptive_stem {
            let t_rescue = capture.then(Instant::now);
            let exact_page_ids: HashSet<i64> = exact_rows.iter().map(|row| row.page_id).collect();
            if let Some(st) = stem_trace.as_mut() {
                st.exact_pages = Some(exact_page_ids.len());
            }
            if self.calendar {
                if let Some(st) = stem_trace.as_mut() {
                    st.skip_reason = Some("calendar".to_owned());
                    st.rescue_ms = t_rescue.map(|t| t.elapsed().as_secs_f64() * 1000.0);
                }
            } else if weights.is_empty() {
                if let Some(st) = stem_trace.as_mut() {
                    st.skip_reason = Some("empty_weights".to_owned());
                    st.rescue_ms = t_rescue.map(|t| t.elapsed().as_secs_f64() * 1000.0);
                }
            } else if spare == 0 {
                if let Some(st) = stem_trace.as_mut() {
                    st.skip_reason = Some("full_baseline".to_owned());
                    st.admitted_limit = Some(0);
                    st.rescue_ms = t_rescue.map(|t| t.elapsed().as_secs_f64() * 1000.0);
                }
            } else if ranking::protects_date(
                &baseline.pages,
                &candidates,
                self.intent.as_ref(),
                exact_support.as_ref(),
            ) {
                if let Some(st) = stem_trace.as_mut() {
                    st.skip_reason = Some("on_date_supported".to_owned());
                    st.admitted_limit = Some(0);
                    st.rescue_ms = t_rescue.map(|t| t.elapsed().as_secs_f64() * 1000.0);
                }
            } else if weights.missing_expression().is_none() {
                if let Some(st) = stem_trace.as_mut() {
                    st.skip_reason = Some("no_missing_attribute".to_owned());
                    st.admitted_limit = Some(0);
                    st.rescue_ms = t_rescue.map(|t| t.elapsed().as_secs_f64() * 1000.0);
                }
            } else if let Some(expr) =
                ranking::rescue_expression(self, candidates.mode_used, &weights)
            {
                if !retrieval_index::is_porter_enabled(self.connection)? {
                    if allow_porter_retry {
                        return Ok(Attempt::NeedsPorter);
                    }
                    if let Some(st) = stem_trace.as_mut() {
                        st.skip_reason = Some("porter_unavailable".to_owned());
                        st.admitted_limit = Some(0);
                        st.rescue_ms = t_rescue.map(|t| t.elapsed().as_secs_f64() * 1000.0);
                    }
                } else {
                    let t_query = capture.then(Instant::now);
                    let hits = map_passage_query_error(
                        lookup::full_text(
                            self,
                            PORTER_FTS,
                            &expr,
                            ranking::candidate_limit(self.options, limit),
                        ),
                        &expr,
                    )?;
                    if let Some(st) = stem_trace.as_mut() {
                        st.query_ms = t_query.map(|t| t.elapsed().as_secs_f64() * 1000.0);
                        st.hit_chunks = Some(hits.len());
                    }
                    if !hits.is_empty() {
                        let hit_ids: Vec<i64> = hits.iter().map(|&(id, _)| id).collect();
                        let t_extra = capture.then(Instant::now);
                        let mut loaded = load_chunks_by_ids(self.connection, &hit_ids)?;
                        let extra_ms = t_extra.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
                        load_ms += extra_ms;
                        if let Some(st) = stem_trace.as_mut() {
                            st.reload_ms = Some(extra_ms);
                        }
                        // Exclude every page already present in exact candidates, even
                        // pages filtered out by --min-score.
                        loaded.retain(|row| !exact_page_ids.contains(&row.page_id));
                        let novel_ids: HashSet<i64> =
                            loaded.iter().map(|row| row.chunk_id).collect();
                        let novel_hits: Vec<(i64, f64)> = hits
                            .into_iter()
                            .filter(|(id, _)| novel_ids.contains(id))
                            .collect();
                        let novel_page_count = loaded
                            .iter()
                            .map(|row| row.page_id)
                            .collect::<HashSet<_>>()
                            .len();
                        if let Some(st) = stem_trace.as_mut() {
                            st.novel_chunks = Some(novel_hits.len());
                            st.novel_pages = Some(novel_page_count);
                        }
                        if !novel_hits.is_empty() {
                            report.candidates += novel_hits.len();
                            rescue_rows = loaded;
                            rescue_hits = novel_hits;
                            rescue_expr_used = Some(expr);
                        }
                    } else if let Some(st) = stem_trace.as_mut() {
                        st.novel_chunks = Some(0);
                        st.novel_pages = Some(0);
                    }
                    if let Some(st) = stem_trace.as_mut() {
                        st.rescue_ms = t_rescue.map(|t| t.elapsed().as_secs_f64() * 1000.0);
                    }
                }
            } else if let Some(st) = stem_trace.as_mut() {
                st.skip_reason = Some("mode_excluded".to_owned());
                st.admitted_limit = Some(0);
                st.rescue_ms = t_rescue.map(|t| t.elapsed().as_secs_f64() * 1000.0);
            }
        }

        let (rescue_candidates, rescue_pages, total_novel_ranked) =
            if let Some(expr) = rescue_expr_used {
                let (rc, rp, total_novel) = ranking::rank_rescue(
                    self,
                    &rescue_hits,
                    &rescue_rows,
                    expr,
                    baseline.baseline_scale,
                    spare,
                );
                (Some(rc), rp, total_novel)
            } else {
                (None, Vec::new(), 0)
            };

        if let Some(st) = stem_trace.as_mut()
            && self.stem_policy == StemPolicy::Adaptive
            && st.admitted_limit.is_none()
        {
            st.admitted_limit = Some(rescue_pages.len());
        }

        let ranked_pages = baseline.total_ranked + total_novel_ranked;
        if baseline.pages.is_empty() && rescue_pages.is_empty() {
            if capture {
                report.trace = Some(SearchTrace {
                    schema_version: 1,
                    search_id: None,
                    status: "ok".to_owned(),
                    query: original_query.to_owned(),
                    mode_used: report.mode_used.as_str().to_owned(),
                    temporal_intent: intent_kind.map(str::to_owned),
                    event_window_applied: self.event_window_applied,
                    budget_active: self.options.conversation,
                    turn_budget_base: base_budget,
                    turn_budget_effective: base_budget,
                    context_budget: self.options.context_budget.map(NonZeroUsize::get),
                    budget_expansion_reason: "none".to_owned(),
                    candidates_chunks: report.candidates,
                    ranked_pages,
                    observed_rank_depth: 0,
                    ranked_pages_truncated: false,
                    selected_pages: 0,
                    rendered_pages: None,
                    rendered_truncated: None,
                    top_ranked_pages: Vec::new(),
                    timings_ms: PhaseTimingsMs {
                        collect_ms,
                        load_ms,
                        weights_ms,
                        rank_ms,
                        total_ms: t_total.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0),
                        ..PhaseTimingsMs::default()
                    },
                    stem: stem_trace.map(Box::new),
                    page_limit: Some(page_limit),
                });
            }
            return Ok(Attempt::Complete(report));
        }

        let baseline_count = baseline.pages.len();
        let outline_page_count = if baseline_count > 0 {
            baseline_count
        } else {
            rescue_pages.len()
        };
        let outline = options.outline && !self.subject.raw && terms::outline(self.subject.text);
        let mut conversation = live_dialogue.then(|| {
            passages::Conversation::new(self, root, &literals, weights, outline, outline_page_count)
        });
        let mut select_trace = capture.then(passages::SelectTrace::default);
        let t_select = capture.then(Instant::now);

        let shared_budget = options
            .context_budget
            .map_or(passages::SharedBudget::Unconstrained, |total| {
                passages::SharedBudget::Capped(total.get())
            });
        let mut hits = if baseline_count > 0 {
            passages::select(
                self,
                &candidates,
                passages::SelectBatch {
                    pages: baseline.pages,
                    shared_budget,
                    rank_offset: 0,
                    is_continuation: false,
                },
                limits,
                &mut conversation,
                context,
                select_trace.as_mut(),
            )?
        } else {
            Vec::new()
        };

        if let Some(rc) = rescue_candidates.as_ref()
            && !rescue_pages.is_empty()
        {
            let rescue_budget = match shared_budget {
                passages::SharedBudget::Unconstrained => passages::SharedBudget::Unconstrained,
                passages::SharedBudget::Capped(total) => {
                    let used = passages::charged_chars(&hits);
                    passages::SharedBudget::Capped(total.saturating_sub(used))
                }
            };
            let rescue_hits = passages::select(
                self,
                rc,
                passages::SelectBatch {
                    pages: rescue_pages,
                    shared_budget: rescue_budget,
                    rank_offset: baseline_count,
                    is_continuation: !hits.is_empty(),
                },
                limits,
                &mut conversation,
                context,
                select_trace.as_mut(),
            )?;
            if let Some(st) = stem_trace.as_mut() {
                st.admitted_limit = Some(rescue_hits.len());
            }
            hits.extend(rescue_hits);
        }

        let select_ms = t_select.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
        report.hits = hits;
        report.order_chronologically = outline
            || match options.order {
                ResultOrder::Relevance => false,
                ResultOrder::Chronological => true,
                ResultOrder::Adaptive => terms::chronological(original_query, self.intent.as_ref()),
            };
        if let Some(mut st) = select_trace {
            for overflow in baseline.overflow_trace {
                if st.pages.len() >= trace::MAX_TRACED_PAGES {
                    break;
                }
                st.pages.push(overflow);
            }
            let observed_rank_depth = st.pages.len();
            report.trace = Some(SearchTrace {
                schema_version: 1,
                search_id: None,
                status: "ok".to_owned(),
                query: original_query.to_owned(),
                mode_used: report.mode_used.as_str().to_owned(),
                temporal_intent: intent_kind.map(str::to_owned),
                event_window_applied: self.event_window_applied,
                budget_active: options.conversation,
                turn_budget_base: st.turn_budget_base,
                turn_budget_effective: st.turn_budget_effective,
                context_budget: options.context_budget.map(NonZeroUsize::get),
                budget_expansion_reason: st.budget_expansion_reason.to_owned(),
                candidates_chunks: report.candidates,
                ranked_pages,
                observed_rank_depth,
                ranked_pages_truncated: ranked_pages > observed_rank_depth,
                selected_pages: report.hits.len(),
                rendered_pages: None,
                rendered_truncated: None,
                top_ranked_pages: st.pages,
                timings_ms: PhaseTimingsMs {
                    collect_ms,
                    load_ms,
                    weights_ms,
                    rank_ms,
                    select_ms,
                    total_ms: t_total.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0),
                    open_refresh_ms: None,
                    render_ms: None,
                    cli_total_ms: None,
                    select_breakdown: Some(st.timings),
                },
                stem: stem_trace.map(Box::new),
                page_limit: Some(page_limit),
            });
        }
        Ok(Attempt::Complete(report))
    }

    fn tables(&self) -> &'static [&'static str] {
        if self.use_porter {
            &[CHUNKS_FTS, PORTER_FTS]
        } else {
            &[CHUNKS_FTS]
        }
    }

    fn is_adaptive_stem(&self) -> bool {
        self.stem_policy == StemPolicy::Adaptive
    }
}

/// Resolves one cutoff for all channels. An explicit version cutoff takes
/// precedence over one in the query.
fn effective_version(
    query: &Query<'_>,
    options: &PassageSearchOptions,
) -> (VersionFilter, TemporalQuery, bool) {
    let mut version = options.version;
    let use_intent = options.temporal_intent || options.event_window;
    if query.raw || !(use_intent || options.auto_as_of) {
        return (version, TemporalQuery::default(), false);
    }
    let mode = if use_intent {
        TemporalMode::Intent
    } else {
        TemporalMode::AutoAsOf
    };
    let mut temporal = extract_temporal_intent(query.text, mode, options.reference_date);
    let mut event_window_applied = false;
    if let Some(intent) = temporal.intent {
        let event_range = options.event_window && matches!(intent, TemporalIntent::Between { .. });
        if temporal.terms.is_none() || event_range {
            // A calendar lookup or explicit --event-window range restricts
            // eligible sessions to the named dates.
            version.time = intent.restrict(version.time);
            event_window_applied = event_range;
        } else if version.has_bounds() {
            // Explicit filters take precedence over ranking cues.
            temporal.intent = None;
        }
    }
    version.as_of = version.as_of.or(temporal.as_of);
    (version, temporal, event_window_applied)
}

/// Refreshes the whole index even when querying a single folder.
fn open_index(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    need_porter: bool,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(Connection, RelativePath), SearchError> {
    let scope = name::resolve_scope(listing, name, context, notices)?;
    let tree = listing.timed_walk(&RelativePath::root(), context, notices)?;
    let files = tree.markdown_pages();
    let root = listing.root();
    let policy = settings.timestamp().map_err(SearchError::Settings)?;
    let connection =
        retrieval_index::open_and_refresh(root, &files, policy, need_porter, context, notices)?;
    Ok((connection, scope))
}

/// Resolves a folder against saved paths, preferring the original spelling
/// over a unique case-insensitive match.
fn snapshot_scope(connection: &Connection, name: &str) -> Result<RelativePath, SearchError> {
    if name.starts_with('/') {
        return Err(SearchError::InvalidSnapshotScope(name.to_owned()));
    }
    let parts: Vec<_> = name
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let requested = RelativePath::new(parts.join("/"))
        .map_err(|_error| SearchError::InvalidSnapshotScope(name.to_owned()))?;
    if requested.is_root() {
        return Ok(requested);
    }
    let mut statement = connection.prepare("SELECT DISTINCT folder FROM pages")?;
    let folders = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut matches = BTreeSet::new();
    let folded = name::casefolded(requested.as_str().as_bytes());
    for folder in folders {
        let folder = folder?;
        let path = folder
            .split('/')
            .take(parts.len())
            .collect::<Vec<_>>()
            .join("/");
        if path == requested.as_str() {
            return Ok(requested);
        }
        if name::casefolded(path.as_bytes()) == folded {
            matches.insert(path);
        }
    }
    if matches.len() == 1 {
        return RelativePath::new(matches.pop_first().expect("one folder"))
            .map_err(|_error| SearchError::InvalidSnapshotScope(name.to_owned()));
    }
    Err(SearchError::Scope(name::ResolveNameError::FolderNotFound {
        name: name.to_owned(),
        hint: None,
    }))
}

/// Page and time filters shared by direct and related passages.
#[derive(Clone, Copy)]
struct Eligibility<'a> {
    scope: &'a RelativePath,
    version: VersionFilter,
    tag: Option<&'a str>,
}

impl Eligibility<'_> {
    /// Restricts a query joining `chunks c` and `pages p`.
    fn append(self, sql: &mut String, params: &mut Vec<Value>) {
        append_scope_filter(sql, params, self.scope);
        let version = self.version;
        if let Some(after) = version.time.after {
            sql.push_str(" AND COALESCE(c.event_us, p.event_us, p.created_us) >= ?");
            params.push(Value::Integer(after));
        }
        if let Some(before) = version.time.before {
            sql.push_str(" AND COALESCE(c.event_us, p.event_us, p.created_us) < ?");
            params.push(Value::Integer(before));
        }
        if let Some(as_of) = version.as_of {
            // Creation, the page event and the chunk must all be known by the cutoff.
            // A dated heading can supply the only date on an otherwise undated page.
            sql.push_str(
                " AND (p.created_us IS NULL OR p.created_us <= ?) \
                  AND (p.event_us IS NULL OR p.event_us <= ?) \
                  AND COALESCE(c.event_us, p.event_us, p.created_us) <= ?",
            );
            params.extend(std::iter::repeat_n(Value::Integer(as_of), 3));
        }
        if let Some(changed_since) = version.changed_since {
            sql.push_str(" AND COALESCE(p.updated_us, p.event_us, p.created_us) >= ?");
            params.push(Value::Integer(changed_since));
        }
        if version.current_only {
            sql.push_str(
                " AND (p.memory_id IS NULL OR NOT EXISTS (\
                    SELECT 1 FROM revisions r WHERE r.older_memory_id = p.memory_id",
            );
            if let Some(as_of) = version.as_of {
                sql.push_str(" AND r.effective_us <= ?");
                params.push(Value::Integer(as_of));
            }
            sql.push_str("))");
        }
        if let Some(tag) = self.tag {
            sql.push_str(&format!(
                " AND c.page_id IN (SELECT t.page_id FROM {CHUNKS_FTS} \
                 JOIN chunks t ON t.id = {CHUNKS_FTS}.rowid WHERE {CHUNKS_FTS} MATCH ?)",
            ));
            params.push(Value::Text(format!("tags:{}", quoted(tag))));
        }
    }
}

/// A chunk and its page metadata.
#[derive(Debug, Clone)]
struct ChunkRow {
    chunk_id: i64,
    page_id: i64,
    ordinal: i64,
    path: String,
    title: String,
    span: SourceSpan,
    heading: String,
    heading_span: Option<SourceSpan>,
    event_us: Option<i64>,
    page_event_us: Option<i64>,
    created_us: Option<i64>,
    updated_us: Option<i64>,
    text: String,
    match_field: Option<String>,
}

impl ChunkRow {
    fn timestamp(&self) -> Option<i64> {
        self.event_us.or(self.page_event_us).or(self.created_us)
    }

    fn page_meta(&self) -> PageMeta {
        PageMeta {
            title: self.title.clone(),
            event_date: self.page_event_us.and_then(format_date),
            event_at: self.page_event_us,
            created_at: self.created_us,
            updated_at: self.updated_us,
        }
    }
}

/// Columns shared by the ranked hits and their neighbors.
const CHUNK_ROWS: &str = "SELECT c.id, c.page_id, c.ordinal, p.path, p.title, \
    c.byte_start, c.byte_end, c.line_start, c.line_end, \
    c.heading, c.heading_line, c.event_us, p.event_us, \
    p.created_us, p.updated_us, c.text, c.match_field, c.heading_start, c.heading_end FROM chunks c \
    JOIN pages p ON p.id = c.page_id";

fn load_chunks_by_ids(connection: &Connection, ids: &[i64]) -> Result<Vec<ChunkRow>, SearchError> {
    let mut out = Vec::with_capacity(ids.len());
    for batch in ids.chunks(CHUNK_ID_BATCH) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!("{CHUNK_ROWS} WHERE c.id IN ({placeholders})");
        let mut statement = connection.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(batch), map_chunk_row)?;
        for row in rows {
            out.push(row?);
        }
    }
    Ok(out)
}

/// rusqlite reads signed integers. Reject malformed source coordinates.
fn coordinate<T: TryFrom<i64>>(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<T> {
    let value = row.get(column)?;
    T::try_from(value).map_err(|_error| rusqlite::Error::IntegralValueOutOfRange(column, value))
}

fn map_chunk_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChunkRow> {
    let heading_span = if let Some(value) = row.get::<_, Option<i64>>(10)? {
        let line = usize::try_from(value)
            .map_err(|_error| rusqlite::Error::IntegralValueOutOfRange(10, value))?;
        Some(SourceSpan {
            byte_start: coordinate(row, 17)?,
            byte_end: coordinate(row, 18)?,
            line_start: line,
            line_end: line,
        })
    } else {
        None
    };
    Ok(ChunkRow {
        chunk_id: row.get(0)?,
        page_id: row.get(1)?,
        ordinal: row.get(2)?,
        path: row.get(3)?,
        title: row.get(4)?,
        span: SourceSpan {
            byte_start: coordinate(row, 5)?,
            byte_end: coordinate(row, 6)?,
            line_start: coordinate(row, 7)?,
            line_end: coordinate(row, 8)?,
        },
        heading: row.get(9)?,
        heading_span,
        event_us: row.get(11)?,
        page_event_us: row.get(12)?,
        created_us: row.get(13)?,
        updated_us: row.get(14)?,
        text: row.get(15)?,
        match_field: row.get(16)?,
    })
}

/// The index overlaps chunks by whole lines. Count lines instead of
/// bytes because raw CRLF endings normalize to LF in stored text.
fn fresh_lines(text: &str, start_line: usize, previous_end: usize) -> &str {
    if start_line > previous_end {
        return text;
    }
    text.match_indices('\n')
        .nth(previous_end - start_line)
        .map_or("", |(offset, _)| &text[offset + 1..])
}
