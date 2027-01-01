//! Opt-in structured retrieval diagnostics for `WIKI_SEARCH_TRACE`.
//!
//! Captures candidate survival, budget redistribution, turn-selection counts,
//! and sub-phase latencies without altering stdout or default runtime cost.

use serde::Serialize;

/// Maximum ranked pages recorded per trace entry so diagnostic output stays bounded.
pub(crate) const MAX_TRACED_PAGES: usize = 100;

/// Optional nested breakdown of [`PhaseTimingsMs::select_ms`] in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SelectTimingsMs {
    /// Highlight extraction for anchor chunks (`lookup::highlights`).
    pub anchor_highlight_ms: f64,
    /// Reading raw page bytes from disk (`read::read_bytes`).
    pub source_read_ms: f64,
    /// SHA-256 digest lookup and verification.
    pub digest_ms: f64,
    /// Building `LineMap` from raw page bytes.
    pub line_map_ms: f64,
    /// Parsing speaker turns from `LineMap`.
    pub transcript_parse_ms: f64,
    /// SQLite FTS5 chunk/highlight lookup inside `positions::locate`.
    pub positions_sql_ms: f64,
    /// Span decoding / ASCII token scanning inside `positions::locate`.
    pub positions_decode_ms: f64,
    /// Turn lexical + chunk-overlap scoring (`score::turns`).
    pub turn_score_ms: f64,
    /// Budgeted turn & coverage selection (`selection::select`).
    pub selection_ms: f64,
    /// Coalescing selected turns into output passages and resolving dates.
    pub excerpt_render_ms: f64,
}

impl SelectTimingsMs {
    /// Adds another page's selection timings into this aggregate.
    pub(crate) fn add_assign(&mut self, other: &Self) {
        self.anchor_highlight_ms += other.anchor_highlight_ms;
        self.source_read_ms += other.source_read_ms;
        self.digest_ms += other.digest_ms;
        self.line_map_ms += other.line_map_ms;
        self.transcript_parse_ms += other.transcript_parse_ms;
        self.positions_sql_ms += other.positions_sql_ms;
        self.positions_decode_ms += other.positions_decode_ms;
        self.turn_score_ms += other.turn_score_ms;
        self.selection_ms += other.selection_ms;
        self.excerpt_render_ms += other.excerpt_render_ms;
    }
}

/// Sub-phase wall latencies in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PhaseTimingsMs {
    /// Candidate collection and graph expansion (`Candidates::collect`).
    pub collect_ms: f64,
    /// SQLite chunk hydration (`load_chunks_by_ids`).
    pub load_ms: f64,
    /// Query term weighting (`Weights::from_index`).
    pub weights_ms: f64,
    /// Page ranking and support checks (`Candidates::rank`).
    pub rank_ms: f64,
    /// Passage and conversation excerpt extraction (`passages::select`).
    pub select_ms: f64,
    /// End-to-end passage query execution time (collect through passage selection).
    pub total_ms: f64,
    /// Optional time spent opening/refreshing the retrieval index or snapshot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_refresh_ms: Option<f64>,
    /// Optional time spent rendering results to stdout (`wiki-cli`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_ms: Option<f64>,
    /// Optional end-to-end CLI `search::run` wall time through render (`wiki-cli`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli_total_ms: Option<f64>,
    /// Optional nested breakdown of `select_ms`, populated when tracing is active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub select_breakdown: Option<SelectTimingsMs>,
}

/// Turn-selection telemetry collected inside conversation selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct SelectionStats {
    /// Outline sample turns added before relevance selection.
    pub outline_turns: usize,
    /// Primary exchange turns placed first.
    pub primary_turns: usize,
    /// Turns reserved specifically to cover uncovered query terms.
    pub coverage_reserved_turns: usize,
    /// Clipped coverage turns expanded using spare budget.
    pub coverage_expanded_turns: usize,
    /// Matched turns that were not selected due to budget or clipping limits.
    pub dropped_matched_turns: usize,
    /// Highest total score among dropped matched turns, if any.
    pub top_dropped_score: Option<f64>,
}

/// Adaptive stemming decision and yield diagnostics, populated only when
/// `WIKI_SEARCH_TRACE` is active.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct StemTrace {
    /// Active stemming policy (`off`, `global`, or `adaptive`).
    pub policy: String,
    /// Reason adaptive rescue was skipped or disabled, if applicable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<String>,
    /// Distinct exact candidate pages before adaptive Porter rescue.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exact_pages: Option<usize>,
    /// Wall milliseconds spent strictly inside the Porter FTS lookup (`lookup::full_text`).
    /// `None` when no Porter query executed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query_ms: Option<f64>,
    /// Total wall milliseconds spent inside adaptive Porter rescue.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rescue_ms: Option<f64>,
    /// Wall milliseconds spent hydrating rescued chunks from SQLite (`load_chunks_by_ids`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reload_ms: Option<f64>,
    /// Raw chunk hits returned by the Porter FTS query.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hit_chunks: Option<usize>,
    /// Rescued chunks admitted from pages absent from the exact candidate pool.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub novel_chunks: Option<usize>,
    /// Distinct novel pages admitted into the rescue pool by Porter lookup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub novel_pages: Option<usize>,
    /// Porter-only pages appended into spare slots within the requested `--limit`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub admitted_limit: Option<usize>,
}

/// Per-page Porter position-lookup telemetry on adaptive-rescued pages,
/// populated only when tracing is active and lookup executed on this page.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PorterFallbackTrace {
    /// Missing complete ASCII query attributes queried in Porter FTS for this page.
    pub attempted_terms: usize,
    /// Novel byte spans returned by Porter lookup (absent from exact matches).
    pub novel_spans: usize,
    /// Wall milliseconds spent in Porter position lookup for this page.
    pub wall_ms: f64,
}

/// Per-page evidence survival and budget accounting.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PageTrace {
    /// Page path below the wiki root.
    pub path: String,
    /// 1-based rank among ranked pages.
    pub rank: usize,
    /// Raw fused relevance score.
    pub score: f64,
    /// Normalized relevance score in `[0.0, 1.0]`.
    pub normalized_score: f64,
    /// Whether this page received non-zero excerpt budget and stayed in results.
    pub selected: bool,
    /// Whether per-page character budgeting was actively enforced for this search.
    pub budget_active: bool,
    /// Character budget assigned to this page (`0` when budget is inactive).
    pub budget_chars: usize,
    /// Total excerpt text characters emitted for this page.
    pub used_chars: usize,
    /// Characters charged against budget including inter-passage separators.
    pub charged_chars: usize,
    /// Unused character budget remaining on this page (`0` when budget is inactive).
    pub spare_chars: usize,
    /// Number of returned passages for this page.
    pub passages: usize,
    /// Outline turns selected on this page.
    pub outline_turns: usize,
    /// Primary exchange turns selected on this page.
    pub primary_turns: usize,
    /// Coverage-reserved turns selected on this page.
    pub coverage_reserved_turns: usize,
    /// Clipped coverage turns expanded on this page.
    pub coverage_expanded_turns: usize,
    /// Matched turns dropped on this page.
    pub dropped_matched_turns: usize,
    /// Top score among dropped matched turns on this page.
    pub top_dropped_score: Option<f64>,
    /// Whether this page entered results exclusively via adaptive Porter rescue.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub porter_only: Option<bool>,
    /// Leading chunk's relative BM25 score (`0.0..=1.0`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead_relative_bm25: Option<f64>,
    /// Leading chunk or page timestamp in UTC microseconds, if present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp_us: Option<i64>,
    /// Whether this page had a strict (`All`-mode) match.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    /// Whether this page passed exact attribute support (`None` when unevaluated or rescue-only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute_supported: Option<bool>,
    /// Porter position-lookup diagnostics on rescued pages, populated only when lookup ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub porter_fallback: Option<PorterFallbackTrace>,
    /// Short SHA-256 hex digest over final emitted passage `(byte_start, byte_end, len)` ranges.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub final_window_digest: Option<String>,
}

/// Complete structured trace record for one passage search execution.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchTrace {
    /// Stable schema version for structured trace consumers.
    pub schema_version: u32,
    /// Optional caller-supplied correlation identifier (`WIKI_SEARCH_TRACE_ID`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_id: Option<String>,
    /// Execution status (`ok` or `error`).
    pub status: String,
    /// Raw query string passed by the caller.
    pub query: String,
    /// Widest query combination mode used (`all`, `relaxed`, `any`).
    pub mode_used: String,
    /// Inferred temporal intent category (`on_date`, `between`, `after`, `relative_window`), if any.
    pub temporal_intent: Option<String>,
    /// Whether `--event-window` strictly restricted a closed `Between` date range.
    pub event_window_applied: bool,
    /// Whether conversation character budgeting was active for this search.
    pub budget_active: bool,
    /// Base per-page `--turn-budget` before redistribution.
    pub turn_budget_base: usize,
    /// Effective per-page turn cap after `--expand-budget`.
    pub turn_budget_effective: usize,
    /// Shared `--context-budget`, if set.
    pub context_budget: Option<usize>,
    /// Reason per-page budget expanded (`expand_budget` or `none`).
    pub budget_expansion_reason: String,
    /// Candidate chunks collected before page ranking.
    pub candidates_chunks: usize,
    /// Total distinct ranked pages before `--limit` truncation.
    pub ranked_pages: usize,
    /// Number of ranked pages captured in `top_ranked_pages`.
    pub observed_rank_depth: usize,
    /// Whether `ranked_pages` exceeded `top_ranked_pages.len()`.
    pub ranked_pages_truncated: bool,
    /// Distinct pages emitted by passage selection (pre-`--max-bytes`).
    pub selected_pages: usize,
    /// Distinct pages actually rendered to stdout (post-`--max-bytes`), if set by CLI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendered_pages: Option<usize>,
    /// Whether `--max-bytes` truncated the rendered response, if set by CLI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendered_truncated: Option<bool>,
    /// Bounded top-ranked page survival records (up to `MAX_TRACED_PAGES`).
    pub top_ranked_pages: Vec<PageTrace>,
    /// Sub-phase latencies in milliseconds.
    pub timings_ms: PhaseTimingsMs,
    /// Adaptive/global stemming policy and rescue yield diagnostics.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stem: Option<Box<StemTrace>>,
    /// Requested page `--limit` applied during ranking.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_limit: Option<usize>,
}
