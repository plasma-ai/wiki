//! The `search` command. The default search ranks pages. A passage
//! search uses its own index and can expand hits into related passages.

use std::num::NonZeroU64;
use std::num::NonZeroUsize;

use clap::Args;
use clap::ValueEnum;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::notice::Level;
use wiki_core::retrieval;
use wiki_core::retrieval::ExpansionOptions;
use wiki_core::retrieval::PassageSearchOptions;
use wiki_core::retrieval::ResultOrder;
use wiki_core::retrieval::VersionFilter;
use wiki_core::root::Inside;
use wiki_core::search;
use wiki_core::search::DEFAULT_SNIPPET_TOKENS;
use wiki_core::search::MAX_SNIPPET_TOKENS;
use wiki_core::search::Query;
use wiki_core::search::QueryMode;
use wiki_core::search::SearchError;
use wiki_core::search::SearchOptions;
use wiki_core::settings::Settings;
use wiki_core::temporal::TimeFilter;
use wiki_core::temporal::parse_as_of_bound;
use wiki_core::temporal::parse_bound;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::app::root::RootArgs;
use crate::config::Config;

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
    // The query, the name and the tag are taken as UTF-8, as SQLite and the
    // resolution read them, so one that is not is a usage error.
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
        help = "Maximum number of ranked pages to return (at least 1; defaults to 10)"
    )]
    limit: Option<i64>,
    #[arg(long, help = "Require a frontmatter tag token")]
    tag: Option<String>,
    #[arg(long, help = "Treat the final query term as a prefix")]
    prefix: bool,
    #[arg(long, help = "Interpret the query as raw FTS5 syntax")]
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
        help = "Set the snippet or excerpt length for page search (1-64 tokens, default 12)"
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

// Each of these options requires the passage index.
#[derive(Debug, Args, Default)]
#[command(next_help_heading = "Passage search (implies --unit passage)")]
struct PassageArgs {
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
        value_name = "INTEGER",
        help = "Include up to this many adjacent passages on each side of a hit"
    )]
    neighbors: Option<usize>,
    #[arg(
        long,
        value_name = "INTEGER",
        value_parser = clap::value_parser!(u8).range(0..=2),
        help = "Follow links between passages up to this many times (0-2)"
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
        help = "Limit dialogue characters per page (default 4000, implies --conversation)"
    )]
    turn_budget: Option<NonZeroUsize>,
    #[arg(
        long,
        value_name = "INTEGER",
        help = "Limit dialogue characters across all hits (implies --conversation)"
    )]
    context_budget: Option<NonZeroUsize>,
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
        help = "Select relevant excerpts from long turns (implies --conversation)"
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
        help = "Favor passages that support the requested facts (no score adjustment with --raw)"
    )]
    support_aware: bool,
    #[arg(
        long,
        help = "Include a timeline for ordering and summary queries (implies --conversation)"
    )]
    outline: bool,
}

impl SearchArgs {
    /// Checks the page filters before resolving the wiki.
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
            time: TimeFilter {
                after: self.after.as_deref().map(parse_bound).transpose()?,
                before: self.before.as_deref().map(parse_bound).transpose()?,
            },
        })
    }

    /// Selects the passage index only when the command needs it.
    fn passage_options(
        &self,
        options: &SearchOptions,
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
        let defaults = PassageArgs::default();
        let args = self.passage.as_ref().unwrap_or(&defaults);
        Ok(Some(PassageSearchOptions {
            mode: options.mode,
            candidates: options.candidates,
            passages: options.passages,
            neighbors: args.neighbors.unwrap_or(0),
            stem: args.stem,
            min_score: options.min_score,
            version: VersionFilter {
                time: options.time,
                as_of: args.as_of.as_deref().map(parse_as_of_bound).transpose()?,
                changed_since: args.changed_since.as_deref().map(parse_bound).transpose()?,
                current_only: args.current_only,
            },
            expansion: ExpansionOptions {
                hops: args.hops.unwrap_or(0),
                entities: args.entities,
                ..ExpansionOptions::default()
            },
            snapshot: args.snapshot.clone(),
            blend: args.blend,
            facets: args.facets,
            conversation: args.conversation
                || args.focused
                || args.outline
                || args.turn_budget.is_some()
                || args.context_budget.is_some(),
            turn_budget: args.turn_budget,
            order,
            resolve_dates: args.resolve_dates,
            auto_as_of: args.auto_as_of,
            focused: args.focused,
            reference_date: args
                .reference_date
                .as_deref()
                .map(parse_bound)
                .transpose()?,
            temporal_intent: args.temporal_intent || args.reference_date.is_some(),
            support_aware: args.support_aware,
            outline: args.outline,
            context_budget: args.context_budget,
            // Keep the most relevant hits within the budget before ordering by date.
            defer_sort: self.max_bytes.is_some(),
        }))
    }
}

/// Runs the search, reporting its warnings before the results or an error.
/// Check the path, prefix and limit in that order.
pub(crate) fn run(
    output: &mut Output,
    args: &SearchArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    let path = args.root.checked_path()?;
    if args.prefix && args.raw {
        return Err(CommandError::ExclusiveOptions {
            first: "--prefix",
            second: "--raw",
        });
    }
    let limit = match args.limit {
        None => None,
        Some(limit) => Some(u64::try_from(limit).ok().and_then(NonZeroU64::new).ok_or(
            CommandError::BelowBound {
                option: "--limit",
                bound: 1,
            },
        )?),
    };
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
    let settings = Settings::new(resolved.root.clone(), config.tzpath.clone());
    let mut listing = Listing::new(
        resolved.root,
        PatternSource::Settings(&settings),
        &config.git,
    );
    let query = Query {
        text: &args.query,
        tag: args.tag.as_deref(),
        prefix: args.prefix,
        raw: args.raw,
    };
    let name = args.name.as_deref().unwrap_or_default();
    let evidence = if let Some(passage) = passage {
        retrieval::search_passages(
            &mut listing,
            &settings,
            &query,
            name,
            limit,
            &passage,
            context,
        )
    } else if args.passages.is_some()
        || args.section
        || args.with_heading
        || args.show_meta
        || args.max_bytes.is_some()
    {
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
        let pages = search::search_with_options(
            &mut listing,
            &settings,
            &query,
            name,
            limit,
            &options,
            context,
        );
        let found = report(output, pages)?;
        render::pages(output, &found, args.json)?;
        return outcome(output, found.is_empty());
    };
    let report = report(output, evidence)?;
    let empty = report.hits.is_empty();
    render::evidence(output, args, report)?;
    outcome(output, empty)
}

/// Reports a search's warnings even when the command fails.
fn report<T>(output: &mut Output, run: Run<T, SearchError>) -> Result<T, CommandError> {
    for notice in run.notices {
        if notice.level() == Level::Warning {
            output.event(&notice)?;
        }
    }
    Ok(run.result?)
}

/// No match is a negative answer. Trimming hits to fit a byte limit does
/// not turn a match into a miss.
fn outcome(output: &mut Output, empty: bool) -> Result<CommandOutcome, CommandError> {
    if empty {
        output.notice("No matches found.")?;
        return Ok(CommandOutcome::Negative);
    }
    Ok(CommandOutcome::Success)
}
