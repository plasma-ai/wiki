//! The `search` command. The default search ranks pages. A passage
//! search uses its own index and can expand hits into related passages.

use std::num::NonZeroU64;
use std::num::NonZeroUsize;

use clap::Args;
use clap::ValueEnum;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::retrieval;
use wiki_core::retrieval::PassageSearchOptions;
use wiki_core::retrieval::ResultOrder;
use wiki_core::root::Inside;
use wiki_core::search;
use wiki_core::search::DEFAULT_LIMIT;
use wiki_core::search::DEFAULT_SNIPPET_TOKENS;
use wiki_core::search::MAX_SNIPPET_TOKENS;
use wiki_core::search::Query;
use wiki_core::search::QueryMode;
use wiki_core::search::SearchOptions;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;
use wiki_core::walk::Listing;

use crate::app::args::time_filter;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::JsonFormat;
use crate::app::output::Output;
use crate::app::root;
use crate::app::root::RootArgs;
use crate::app::search::passage::PassageArgs;
use crate::config::Config;

mod passage;
mod render;

/// The unit to rank before grouping the results by page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum UnitArg {
    /// Rank whole pages (default).
    Page,
    /// Rank passages and group them by page.
    Passage,
}

/// The order in which to present hits selected by relevance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum OrderArg {
    /// Show the most relevant hits first (default).
    Relevance,
    /// Sort top hits by date, earliest first and undated last.
    Chronological,
    /// Use date order for time-sensitive queries and relevance otherwise.
    Adaptive,
}

/// The arguments of `search`.
#[derive(Debug, Args)]
#[command(
    about = "Search wiki pages through ranked full-text retrieval",
    long_about = "Search wiki pages through ranked full-text retrieval\n\n\
        Wiki ranks whole pages by default. Use --passages N to show up to N excerpts per page. \
        Use --unit passage to rank individual passages. --limit counts pages in both modes.\n\n\
        Live searches refresh the index before each query. A match exits 0, no match exits 1, \
        and a command error exits 2.\n\n\
        Use --json in scripts. The document contains a results array and summary.results. \
        No match returns an empty array. An error writes no report."
)]
pub(crate) struct SearchArgs {
    #[arg(help = "Terms to search, combined with AND by default")]
    query: String,
    #[arg(help = "Restrict scope to named subtree (relative path)")]
    name: Option<String>,
    #[command(flatten)]
    root: RootArgs,
    #[arg(
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = format!("Maximum number of ranked pages to return \
            (at least 1; defaults to {DEFAULT_LIMIT})")
    )]
    limit: Option<i64>,
    #[arg(long, help = "Require a frontmatter tag token")]
    tag: Option<String>,
    #[arg(long, help = "Treat the final query term as a prefix")]
    prefix: bool,
    #[arg(
        long,
        help = "Use FTS5 syntax and indexed passages in place of dialogue turns"
    )]
    raw: bool,
    #[arg(
        long,
        conflicts_with_all = ["raw", "any"],
        help = "Try all terms first, then retry with any significant term on a miss"
    )]
    relaxed: bool,
    #[arg(long, conflicts_with = "raw", help = "Match any significant term")]
    any: bool,
    #[arg(
        long,
        value_name = "INTEGER",
        value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_SNIPPET_TOKENS)),
        help = format!("Set the snippet or excerpt length for page search \
            (1-{MAX_SNIPPET_TOKENS} tokens, default {DEFAULT_SNIPPET_TOKENS})")
    )]
    snippet_tokens: Option<u32>,
    #[arg(
        long,
        value_name = "INTEGER",
        help = "Maximum candidates per ranking method before filtering"
    )]
    candidates: Option<NonZeroU64>,
    #[arg(
        long,
        value_name = "FLOAT",
        allow_negative_numbers = true,
        help = "Minimum normalized relevance score from 0 to 1"
    )]
    min_score: Option<f64>,
    #[arg(
        long,
        value_name = "DATE",
        help = "Include entries on or after this ISO date or timestamp"
    )]
    after: Option<String>,
    #[arg(
        long,
        value_name = "DATE",
        help = "Include entries strictly before this ISO date or timestamp"
    )]
    before: Option<String>,
    #[arg(long, value_enum, help = "Rank pages (default) or passages")]
    unit: Option<UnitArg>,
    #[arg(
        long,
        value_enum,
        help = "Order top hits. Chronological and adaptive order use passage search"
    )]
    order: Option<OrderArg>,
    #[arg(long, help = "Emit structured JSON results")]
    json: bool,
    #[arg(
        long,
        requires = "json",
        help = "Emit single-line JSON without indentation (requires --json)"
    )]
    compact_json: bool,
    #[arg(
        long,
        help_heading = "Evidence output",
        value_name = "INTEGER",
        help = "Return up to this many passages per page, with source locations"
    )]
    passages: Option<NonZeroUsize>,
    #[arg(
        long,
        help_heading = "Evidence output",
        conflicts_with = "snippet_tokens",
        help = "Return the enclosing section (page search only, excludes --snippet-tokens)"
    )]
    section: bool,
    #[arg(
        long,
        help_heading = "Evidence output",
        help = "Include the enclosing Markdown heading and its line number"
    )]
    with_heading: bool,
    #[arg(
        long,
        help_heading = "Evidence output",
        help = "Include the page title and dates"
    )]
    show_meta: bool,
    #[arg(
        long,
        help_heading = "Evidence output",
        value_name = "INTEGER",
        help = "Limit stdout to this many bytes, including the complete JSON document and newline"
    )]
    max_bytes: Option<NonZeroUsize>,
    // clap supplies this group only when one of its options is present.
    #[command(flatten)]
    passage: Option<PassageArgs>,
}

impl SearchArgs {
    fn checked_limit(&self) -> Result<Option<NonZeroU64>, CommandError> {
        let Some(limit) = self.limit else {
            return Ok(None);
        };
        let Some(limit) = u64::try_from(limit).ok().and_then(NonZeroU64::new) else {
            return Err(CommandError::BelowBound {
                option: "--limit",
                bound: 1,
            });
        };
        Ok(Some(limit))
    }

    fn json_format(&self) -> Option<JsonFormat> {
        self.json.then_some(if self.compact_json {
            JsonFormat::Compact
        } else {
            JsonFormat::Pretty
        })
    }

    /// Page ranking can produce either snippets or passages with source locations.
    fn needs_evidence(&self) -> bool {
        self.passages.is_some()
            || self.section
            || self.with_heading
            || self.show_meta
            || self.max_bytes.is_some()
    }

    fn page_options(&self) -> Result<SearchOptions, CommandError> {
        if self
            .min_score
            .is_some_and(|score| !(0.0..=1.0).contains(&score))
        {
            return Err(CommandError::InvalidOptionValue {
                option: "--min-score",
                reason: "must be between 0.0 and 1.0".to_owned(),
            });
        }
        let mode = if self.any {
            QueryMode::Any
        } else if self.relaxed {
            QueryMode::Relaxed
        } else {
            QueryMode::All
        };
        Ok(SearchOptions {
            mode,
            snippet_tokens: self.snippet_tokens.unwrap_or(DEFAULT_SNIPPET_TOKENS),
            candidates: self.candidates,
            passages: self.passages,
            section: self.section,
            min_score: self.min_score,
            time: time_filter(self.after.as_deref(), self.before.as_deref())?,
        })
    }

    /// Selects the passage index only when the command needs it.
    fn passage_options(
        &self,
        page: &SearchOptions,
    ) -> Result<Option<PassageSearchOptions>, CommandError> {
        let order = match self.order.unwrap_or(OrderArg::Relevance) {
            OrderArg::Relevance => ResultOrder::Relevance,
            OrderArg::Chronological => ResultOrder::Chronological,
            OrderArg::Adaptive => ResultOrder::Adaptive,
        };
        if self.unit != Some(UnitArg::Passage)
            && self.passage.is_none()
            && order == ResultOrder::Relevance
        {
            return Ok(None);
        }
        for (given, option) in [
            (self.unit == Some(UnitArg::Page), "--unit page"),
            (self.section, "--section"),
            (self.snippet_tokens.is_some(), "--snippet-tokens"),
        ] {
            if given {
                return Err(CommandError::InvalidOptionValue {
                    option,
                    reason: "cannot be used with passage search".to_owned(),
                });
            }
        }
        self.passage
            .as_ref()
            .unwrap_or(&PassageArgs::default())
            .options(page, order, self.max_bytes)
            .map(Some)
    }
}

/// Refuses tracked links for the selected index before starting the search.
pub(crate) fn run(
    output: &mut Output,
    args: &SearchArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    let t_cli = config.search_trace.is_some().then(std::time::Instant::now);
    let path = args.root.checked_path()?;
    if args.prefix && args.raw {
        return Err(CommandError::ExclusiveOptions {
            first: "--prefix",
            second: "--raw",
        });
    }
    let limit = args.checked_limit()?;
    let options = args.page_options()?;
    let passage = args.passage_options(&options)?;
    let writes = match &passage {
        Some(options) if options.snapshot.is_some() => Writes::Snapshot,
        Some(_) => Writes::Retrieval,
        None => Writes::Index,
    };
    let resolved = root::resolve(output, config, path, Inside::Resolve, context)?;
    let links = TrackedLinks::new(&config.git, context);
    resolved.refuse_linked(writes, &links)?;
    let settings = config.settings(resolved.root);
    let mut listing = Listing::from_settings(&settings, &config.git);
    let query = Query {
        text: &args.query,
        tag: args.tag.as_deref(),
        prefix: args.prefix,
        raw: args.raw,
    };
    let name = args.name.as_deref().unwrap_or_default();
    let Run { result, notices } = if let Some(mut passage) = passage {
        passage.capture_trace = config.search_trace.is_some();
        retrieval::search_passages(
            &mut listing,
            &settings,
            &query,
            name,
            limit,
            &passage,
            context,
        )
    } else if args.needs_evidence() {
        search::search_evidence(
            &mut listing,
            &settings,
            &query,
            name,
            limit,
            &options,
            context,
        )
    } else {
        let Run { result, notices } = search::search_with_options(
            &mut listing,
            &settings,
            &query,
            name,
            limit,
            &options,
            context,
        );
        output.warnings(&notices)?;
        let pages = result?;
        let empty = pages.is_empty();
        render::pages(output, pages, args.json_format())?;
        return outcome(output, empty);
    };
    output.warnings(&notices)?;
    let mut report = match result {
        Ok(report) => report,
        Err(err) => {
            if let Some(path) = &config.search_trace {
                let error_trace = retrieval::SearchTrace {
                    schema_version: 1,
                    search_id: config.search_trace_id.clone(),
                    status: "error".to_owned(),
                    query: args.query.clone(),
                    mode_used: "error".to_owned(),
                    temporal_intent: None,
                    event_window_applied: false,
                    budget_active: false,
                    turn_budget_base: 0,
                    turn_budget_effective: 0,
                    context_budget: None,
                    budget_expansion_reason: "none".to_owned(),
                    candidates_chunks: 0,
                    ranked_pages: 0,
                    observed_rank_depth: 0,
                    ranked_pages_truncated: false,
                    selected_pages: 0,
                    rendered_pages: Some(0),
                    rendered_truncated: Some(false),
                    top_ranked_pages: Vec::new(),
                    timings_ms: retrieval::PhaseTimingsMs::default(),
                    stem: None,
                    page_limit: None,
                };
                if let Ok(mut line) = serde_json::to_string(&error_trace) {
                    line.push('\n');
                    let _ = crate::trace::write_private(path, &line);
                }
            }
            return Err(err.into());
        }
    };
    let mut trace = report.trace.take();
    let empty = report.hits.is_empty();
    let t_render = config.search_trace.is_some().then(std::time::Instant::now);
    let render_res = render::evidence(output, args, report);
    let render_ms = t_render.map(|t| t.elapsed().as_secs_f64() * 1000.0);
    if let (Some(path), Some(mut trace)) = (&config.search_trace, trace.take()) {
        trace.search_id = config.search_trace_id.clone();
        trace.timings_ms.render_ms = render_ms;
        trace.timings_ms.cli_total_ms = t_cli.map(|t| t.elapsed().as_secs_f64() * 1000.0);
        match &render_res {
            Ok(stats) => {
                trace.status = "ok".to_owned();
                trace.rendered_pages = Some(stats.rendered_pages);
                trace.rendered_truncated = Some(stats.truncated);
            }
            Err(_) => {
                trace.status = "error".to_owned();
                trace.rendered_pages = Some(0);
                trace.rendered_truncated = Some(true);
            }
        }
        if let Ok(mut line) = serde_json::to_string(&trace) {
            line.push('\n');
            let _ = crate::trace::write_private(path, &line);
        }
    }
    render_res?;
    outcome(output, empty)
}

/// Uses the hit count before trimming so a match succeeds even if no hits fit.
fn outcome(output: &mut Output, empty: bool) -> Result<CommandOutcome, CommandError> {
    if empty {
        output.notice("No matches found.")?;
        return Ok(CommandOutcome::Negative);
    }
    Ok(CommandOutcome::Success)
}
