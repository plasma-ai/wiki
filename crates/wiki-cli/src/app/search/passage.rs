//! Options that require the passage index.

use std::num::NonZeroUsize;

use clap::Args;
use wiki_core::retrieval::DEFAULT_TURN_BUDGET;
use wiki_core::retrieval::ExpansionOptions;
use wiki_core::retrieval::MAX_HOPS;
use wiki_core::retrieval::PassageSearchOptions;
use wiki_core::retrieval::ResultOrder;
use wiki_core::retrieval::VersionFilter;
use wiki_core::search::SearchOptions;
use wiki_core::temporal::parse_as_of_bound;
use wiki_core::temporal::parse_bound;

use crate::app::outcome::CommandError;

#[derive(Debug, Args, Default)]
#[command(next_help_heading = "Passage search (implies --unit passage)")]
pub(super) struct PassageArgs {
    #[arg(
        long,
        value_name = "TIME",
        help = "Include versions known by the given time (dates include the entire UTC day)"
    )]
    as_of: Option<String>,
    #[arg(
        long,
        value_name = "TIME",
        help = "Include only pages modified on or after this date or timestamp"
    )]
    changed_since: Option<String>,
    #[arg(long, help = "Exclude versions superseded by the selected date")]
    current_only: bool,
    #[arg(long, help = "Also match words using Porter stemming")]
    stem: bool,
    #[arg(
        long,
        conflicts_with = "stem",
        help = "Append Porter-stemmed fallback pages into unused slots when a focused conversation query has a missing attribute"
    )]
    adaptive_stem: bool,
    #[arg(
        long,
        value_name = "INTEGER",
        help = "Include up to this many adjacent passages on each side of a hit"
    )]
    neighbors: Option<usize>,
    #[arg(
        long,
        value_name = "INTEGER",
        value_parser = clap::value_parser!(u8).range(0..=i64::from(MAX_HOPS)),
        help = format!("Follow links between passages up to this many times (0-{MAX_HOPS})")
    )]
    hops: Option<u8>,
    #[arg(
        long,
        help = "Also follow mentions of the same entities (enables at least one hop)"
    )]
    entities: bool,
    #[arg(
        long,
        value_name = "ID",
        help = "Search a saved snapshot without walking the wiki"
    )]
    snapshot: Option<String>,
    #[arg(
        long,
        conflicts_with_all = ["raw", "any"],
        help = "Combine hits for all terms with hits for any significant term"
    )]
    blend: bool,
    #[arg(
        long,
        conflicts_with = "raw",
        help = "Favor coverage of distinct parts of a compound query"
    )]
    facets: bool,
    #[arg(
        long,
        help = "Return dialogue turns around each match, or indexed passages with --raw or --snapshot"
    )]
    conversation: bool,
    #[arg(
        long,
        value_name = "INTEGER",
        help = format!("Limit excerpt text in characters per page \
            (default {DEFAULT_TURN_BUDGET}, implies --conversation; \
            spare --context-budget may expand with --expand-budget)")
    )]
    turn_budget: Option<NonZeroUsize>,
    #[arg(
        long,
        value_name = "INTEGER",
        help = "Share a character limit across all excerpts (implies --conversation)"
    )]
    context_budget: Option<NonZeroUsize>,
    #[arg(
        long,
        requires = "context_budget",
        help = "Redistribute spare --context-budget across matched pages up to context_budget / matched_pages"
    )]
    expand_budget: bool,
    #[arg(long, help = "Resolve relative dates using each passage's timestamp")]
    resolve_dates: bool,
    #[arg(
        long,
        conflicts_with = "raw",
        help = "Apply historical cutoffs such as 'as of' and 'up to' in the query"
    )]
    auto_as_of: bool,
    #[arg(
        long,
        help = "Favor the matching exchange when shortening long turns (implies --conversation)"
    )]
    focused: bool,
    #[arg(
        long,
        value_name = "DATE",
        conflicts_with = "raw",
        help = "Resolve relative dates in the query from this date or timestamp (implies --temporal-intent)"
    )]
    reference_date: Option<String>,
    #[arg(
        long,
        conflicts_with = "raw",
        help = "Apply 'before' and 'as of' cutoffs and use other dates to rank matches"
    )]
    temporal_intent: bool,
    #[arg(
        long,
        conflicts_with = "raw",
        help = "Restrict closed date ranges in the query to matching sessions (implies --temporal-intent)"
    )]
    event_window: bool,
    #[arg(
        long,
        help = "Favor passages that support the requested facts (no score adjustment with --raw)"
    )]
    support_aware: bool,
    #[arg(
        long,
        help = "Include a timeline for ordering and summary queries (implies --conversation)"
    )]
    outline: bool,
}

impl PassageArgs {
    /// Combines passage-specific options with the filters shared by both indexes.
    pub(super) fn options(
        &self,
        page: &SearchOptions,
        order: ResultOrder,
        max_bytes: Option<NonZeroUsize>,
    ) -> Result<PassageSearchOptions, CommandError> {
        Ok(PassageSearchOptions {
            mode: page.mode,
            candidates: page.candidates,
            passages: page.passages,
            neighbors: self.neighbors.unwrap_or(0),
            stem: self.stem,
            adaptive_stem: self.adaptive_stem,
            min_score: page.min_score,
            version: VersionFilter {
                time: page.time,
                as_of: self.as_of.as_deref().map(parse_as_of_bound).transpose()?,
                changed_since: self.changed_since.as_deref().map(parse_bound).transpose()?,
                current_only: self.current_only,
            },
            expansion: ExpansionOptions {
                hops: self.hops.unwrap_or(0),
                entities: self.entities,
                ..ExpansionOptions::default()
            },
            snapshot: self.snapshot.clone(),
            blend: self.blend,
            facets: self.facets,
            conversation: self.conversation
                || self.focused
                || self.outline
                || self.turn_budget.is_some()
                || self.context_budget.is_some(),
            turn_budget: self.turn_budget,
            order,
            resolve_dates: self.resolve_dates,
            auto_as_of: self.auto_as_of,
            focused: self.focused,
            reference_date: self
                .reference_date
                .as_deref()
                .map(parse_bound)
                .transpose()?,
            temporal_intent: self.temporal_intent
                || self.reference_date.is_some()
                || self.event_window,
            event_window: self.event_window,
            support_aware: self.support_aware,
            outline: self.outline,
            context_budget: self.context_budget,
            expand_budget: self.expand_budget,
            anchor_first: max_bytes.is_some(),
            capture_trace: false,
        })
    }
}
