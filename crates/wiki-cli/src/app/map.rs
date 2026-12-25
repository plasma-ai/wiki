//! The `map` command for index trees, entity mentions and topics.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::num::NonZeroUsize;
use std::os::unix::ffi::OsStrExt as _;

use clap::ArgGroup;
use clap::Args;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::map;
use wiki_core::map::DescLimit;
use wiki_core::map::MapOptions;
use wiki_core::retrieval;
use wiki_core::root::Inside;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;
use wiki_core::walk::Listing;

use crate::app::args::time_filter;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::app::root::RootArgs;
use crate::config::Config;

mod render;

const DEFAULT_ENTITY_LIMIT: usize = 40;
const DEFAULT_TOPIC_LIMIT: usize = 20;

/// The arguments of `map`.
#[derive(Debug, Args)]
#[command(
    about = "Print a tree of the wiki or list its entities or topics",
    long_about = "Print a tree of the wiki or list its entities or topics\n\n\
        Use --stat to check the size of a tree before printing it. \
        For a list of entities or topics, choose --entities, --entity NAME or \
        --topics and omit the tree options.",
    group(ArgGroup::new("retrieval")
        .args(["entities", "topics", "entity"])
        .conflicts_with_all(["depth", "desc", "no_desc", "desc_limit", "category",
            "markdown", "no_markdown", "words", "no_words", "stat"]))
)]
pub(crate) struct MapArgs {
    #[arg(help = "Restrict scope to named subtree (relative path)")]
    name: Option<String>,
    #[command(flatten)]
    root: RootArgs,
    #[arg(
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Maximum tree depth (0 means top-level only)"
    )]
    depth: Option<i64>,
    // clap keeps the last flag of each pair and omits flag defaults from help.
    #[arg(
        long,
        overrides_with = "no_desc",
        help = "Show descriptions from parent index.  [default: desc]"
    )]
    desc: bool,
    #[arg(long, overrides_with = "desc", help = "Hide descriptions")]
    no_desc: bool,
    #[arg(
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Max characters per description (defaults to the map.desc_limit \
            setting, else untruncated); -1 disables truncation"
    )]
    desc_limit: Option<i64>,
    #[arg(
        long,
        help = "Comma-separated categories (empty string for uncategorized only)"
    )]
    category: Option<OsString>,
    #[arg(
        long,
        overrides_with = "no_markdown",
        help = "Show only Markdown pages and folders"
    )]
    markdown: bool,
    #[arg(
        long,
        overrides_with = "markdown",
        help = "Show only non-Markdown files and folders"
    )]
    no_markdown: bool,
    #[arg(
        long,
        overrides_with = "no_words",
        help = "Show word counts -- \"(page)\" for a page, \"(page/tree)\" for a \
            folder (its index and its whole subtree), k/m-abbreviated past a \
            thousand; cached under .wiki/cache/.  [default: words]"
    )]
    words: bool,
    #[arg(
        long,
        overrides_with = "words",
        help = "Hide word counts and skip the word-count cache"
    )]
    no_words: bool,
    #[arg(
        long,
        help = "Print a one-line size summary of the rendered tree (lines, chars, \
            words) instead of the tree itself"
    )]
    stat: bool,
    #[arg(long, help = "List extracted entities and their source lines")]
    entities: bool,
    #[arg(long, help = "List topics ranked by frequency and specificity")]
    topics: bool,
    #[arg(
        long,
        value_name = "NAME",
        help = "Show mentions of entities matching NAME"
    )]
    entity: Option<String>,
    #[arg(
        long,
        requires = "retrieval",
        value_name = "INTEGER",
        help = format!("Maximum number of results \
            (default {DEFAULT_ENTITY_LIMIT} entities or {DEFAULT_TOPIC_LIMIT} topics)")
    )]
    limit: Option<NonZeroUsize>,
    #[arg(
        long,
        requires = "retrieval",
        value_name = "DATE",
        help = "Include mentions on or after this ISO date or timestamp"
    )]
    after: Option<String>,
    #[arg(
        long,
        requires = "retrieval",
        value_name = "DATE",
        help = "Include mentions strictly before this ISO date or timestamp"
    )]
    before: Option<String>,
    #[arg(
        long,
        requires = "retrieval",
        help = "Emit structured JSON for --entities, --entity, or --topics"
    )]
    json: bool,
}

impl MapArgs {
    fn tree_options(&self) -> Result<MapOptions, CommandError> {
        let depth = self
            .depth
            .map(u64::try_from)
            .transpose()
            .map_err(|_error| CommandError::BelowBound {
                option: "--depth",
                bound: 0,
            })?;
        let desc_limit = match self.desc_limit {
            None => None,
            Some(-1) => Some(DescLimit::Uncut),
            Some(limit) => {
                let limit = u64::try_from(limit).map_err(|_error| CommandError::BelowBound {
                    option: "--desc-limit",
                    bound: -1,
                })?;
                Some(DescLimit::At(limit))
            }
        };
        // An explicit empty list selects uncategorized entries.
        let category = self.category.as_deref().map(|category| {
            category
                .as_bytes()
                .split(|&byte| byte == b',')
                .filter(|part| !part.is_empty())
                .map(|part| OsStr::from_bytes(part).to_owned())
                .collect()
        });
        Ok(MapOptions {
            depth,
            desc: flag(self.desc, self.no_desc).unwrap_or(true),
            desc_limit,
            category,
            markdown: flag(self.markdown, self.no_markdown),
            words: flag(self.words, self.no_words).unwrap_or(true),
        })
    }
}

/// Preserves the distinction between an explicit negative flag and neither flag.
fn flag(yes: bool, no: bool) -> Option<bool> {
    match (yes, no) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    }
}

/// Prints the tree, its size, or a list of topics or entities.
pub(crate) fn run(
    output: &mut Output,
    args: &MapArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    let path = args.root.checked_path()?;
    let options = args.tree_options()?;
    let time = time_filter(args.after.as_deref(), args.before.as_deref())?;
    let resolved = root::resolve(output, config, path, Inside::Resolve, context)?;

    // A tree without word counts writes neither cache.
    let entities = args.entities || args.entity.is_some();
    let writes = if args.topics || entities {
        Some(Writes::Retrieval)
    } else if options.words {
        Some(Writes::Cache)
    } else {
        None
    };
    if let Some(writes) = writes {
        let links = TrackedLinks::new(&config.git, context);
        resolved.refuse_linked(writes, &links)?;
    }
    let settings = config.settings(resolved.root);
    let mut listing = Listing::from_settings(&settings, &config.git);
    let name = args.name.as_deref().unwrap_or_default();
    let limit = args.limit.map(NonZeroUsize::get);
    if args.topics {
        let Run { result, notices } = retrieval::map_topics(
            &mut listing,
            &settings,
            name,
            limit.unwrap_or(DEFAULT_TOPIC_LIMIT),
            time,
            context,
        );
        output.warnings(&notices)?;
        render::list(output, result?, args.json)?;
    } else if entities {
        let Run { result, notices } = retrieval::map_entities(
            &mut listing,
            &settings,
            name,
            args.entity.as_deref(),
            limit.unwrap_or(DEFAULT_ENTITY_LIMIT),
            time,
            context,
        );
        output.warnings(&notices)?;
        render::list(output, result?, args.json)?;
    } else if args.stat {
        let Run { result, notices } =
            map::map_stat(&mut listing, &settings, name, &options, context);
        for notice in &notices {
            output.event(notice)?;
        }
        output.data(&render::summary(result?))?;
    } else {
        let Run { result, notices } = map::map(&mut listing, &settings, name, &options, context);
        for notice in &notices {
            output.event(notice)?;
        }
        let map = result?;
        // The warning for a missing delimiter already explains an empty tree.
        if !map.text.is_empty() {
            output.data(&map.text)?;
        } else if !map.markerless {
            let filtered =
                !name.is_empty() || options.category.is_some() || options.markdown.is_some();
            output.data(if filtered {
                "No entries match."
            } else {
                "Wiki is empty."
            })?;
        }
    }
    Ok(CommandOutcome::Success)
}
