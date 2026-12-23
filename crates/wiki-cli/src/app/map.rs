//! The `map` command, with v1's reading of its pairs of flags and of its
//! list of categories.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::os::unix::ffi::OsStrExt as _;

use clap::ArgGroup;
use clap::Args;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::map;
use wiki_core::map::DescLimit;
use wiki_core::map::MapOptions;
use wiki_core::notice::Level;
use wiki_core::retrieval;
use wiki_core::retrieval::EntitySummary;
use wiki_core::retrieval::TopicSummary;
use wiki_core::root::Inside;
use wiki_core::search::SearchError;
use wiki_core::settings::Settings;
use wiki_core::temporal::TimeFilter;
use wiki_core::temporal::parse_bound;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::app::root::RootArgs;
use crate::config::Config;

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
    // The name is taken as UTF-8, as the resolution reads it, so a name
    // that is not is a usage error where v1 resolves it.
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
    // Each flag has its own help. The last flag of a pair wins.
    // clap prints no default for a flag, so the default of each pair is
    // part of its first flag's help, as v1 prints it.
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
        help = "Maximum number of results (default 40 entities or 20 topics)"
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

/// Runs the `map` command: prints the tree of the wiki, or with `--stat` the
/// size of the tree the same options print, as v1 does.
///
/// The options are checked in v1's order, before the wiki is found: an empty
/// `--path`, then the depth, then the limit of a description. Every notice
/// prints on stderr as v1 streams it. An empty tree says why: that the
/// filters or the scope match nothing, or that the wiki holds nothing, but
/// not where the scope's index lacks its delimiter, which a notice has
/// said.
pub(crate) fn run(
    output: &mut Output,
    args: &MapArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    let path = args.root.checked_path()?;
    if args.depth.is_some_and(|depth| depth < 0) {
        return Err(CommandError::BelowBound {
            option: "--depth",
            bound: 0,
        });
    }
    if args.desc_limit.is_some_and(|limit| limit < -1) {
        return Err(CommandError::BelowBound {
            option: "--desc-limit",
            bound: -1,
        });
    }
    let time = TimeFilter {
        after: args.after.as_deref().map(parse_bound).transpose()?,
        before: args.before.as_deref().map(parse_bound).transpose()?,
    };
    let depth = args.depth.map(|depth| {
        u64::try_from(depth).expect("a depth that passed its check should not be negative")
    });
    let desc_limit = args
        .desc_limit
        .map(|limit| u64::try_from(limit).map_or(DescLimit::Uncut, DescLimit::At));
    let category = args.category.as_deref().map(|category| {
        category
            .as_bytes()
            .split(|&byte| byte == b',')
            .filter(|part| !part.is_empty())
            .map(|part| OsStr::from_bytes(part).to_owned())
            .collect()
    });
    let markdown = flag(args.markdown, args.no_markdown);
    let options = MapOptions {
        depth,
        desc: flag(args.desc, args.no_desc).unwrap_or(true),
        desc_limit,
        category,
        markdown,
        words: flag(args.words, args.no_words).unwrap_or(true),
    };
    let resolved = root::resolve(output, config, path, Inside::Resolve, context)?;
    // Protect the cache used by this view. A tree without counts writes nothing.
    let retrieval = args.entities || args.entity.is_some() || args.topics;
    if retrieval || options.words {
        let links = TrackedLinks::new(&config.git, context);
        let writes = if retrieval {
            Writes::Retrieval
        } else {
            Writes::Cache
        };
        resolved.refuse_linked(writes, &links)?;
    }
    let settings = Settings::new(resolved.root.clone(), config.tzpath.clone());
    let mut listing = Listing::new(
        resolved.root,
        PatternSource::Settings(&settings),
        &config.git,
    );
    let name = args.name.as_deref().unwrap_or_default();
    if retrieval {
        let limit = args.limit.map(NonZeroUsize::get);
        if args.topics {
            let topics = retrieval::map_topics(
                &mut listing,
                &settings,
                name,
                limit.unwrap_or(20),
                time,
                context,
            );
            print_retrieval(
                output,
                topics,
                args.json,
                "topics",
                topics_document,
                render_topics_text,
            )?;
        } else {
            let entities = retrieval::map_entities(
                &mut listing,
                &settings,
                name,
                args.entity.as_deref(),
                limit.unwrap_or(40),
                time,
                context,
            );
            print_retrieval(
                output,
                entities,
                args.json,
                "entities",
                entities_document,
                render_entities_text,
            )?;
        }
        return Ok(CommandOutcome::Success);
    }
    if args.stat {
        let Run { result, notices } =
            map::map_stat(&mut listing, &settings, name, &options, context);
        for notice in &notices {
            output.event(notice)?;
        }
        let stat = result?;
        output.data(&format_summary(stat.lines, stat.chars, stat.words))?;
        return Ok(CommandOutcome::Success);
    }
    let Run { result, notices } = map::map(&mut listing, &settings, name, &options, context);
    for notice in &notices {
        output.event(notice)?;
    }
    let map = result?;
    if !map.text.is_empty() {
        output.data(&map.text)?;
        return Ok(CommandOutcome::Success);
    }
    // A scope or a filter that shows nothing is no sign the wiki holds
    // nothing.
    if !map.markerless {
        if !name.is_empty() || args.category.is_some() || markdown.is_some() {
            output.data("No entries match.")?;
        } else {
            output.data("Wiki is empty.")?;
        }
    }
    Ok(CommandOutcome::Success)
}

/// Returns what a pair of flags says: yes for the first, no for the second,
/// and nothing for neither; the last of them given wins.
fn flag(yes: bool, no: bool) -> Option<bool> {
    match (yes, no) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    }
}

/// Returns v1's one-line size of the tree: its lines, its characters and its
/// words, each with the plural where it is not one.
fn format_summary(lines: usize, chars: usize, words: usize) -> String {
    let plural = |count: usize| if count == 1 { "" } else { "s" };
    format!(
        "{lines} line{}, {chars} char{}, {words} word{}",
        plural(lines),
        plural(chars),
        plural(words)
    )
}

/// Prints the warnings before the result, including on a failed refresh.
fn print_retrieval<T>(
    output: &mut Output,
    run: Run<Vec<T>, SearchError>,
    json: bool,
    kind: &str,
    document: fn(&[T]) -> Vec<Value>,
    render: fn(&[T]) -> String,
) -> Result<(), CommandError> {
    for notice in run.notices {
        if notice.level() == Level::Warning {
            output.event(&notice)?;
        }
    }
    let items = run.result?;
    if json {
        let options = DumpOptions {
            indent: Some(2),
            ensure_ascii: false,
            ..DumpOptions::default()
        };
        let summary = Value::Dict(vec![(kind.to_owned(), Value::Int(Int::from(items.len())))]);
        let value = Value::Dict(vec![
            (kind.to_owned(), Value::List(document(&items))),
            ("summary".to_owned(), summary),
        ]);
        output.data(&json::dumps(&value, options))?;
    } else if items.is_empty() {
        output.data(&format!("No {kind} found."))?;
    } else {
        output.data_text(&render(&items))?;
    }
    Ok(())
}

/// Renders derived-cache entities as evidence-backed plain text.
fn render_entities_text(entities: &[EntitySummary]) -> String {
    let mut out = String::new();
    for entity in entities {
        let plural = if entity.mentions_count == 1 { "" } else { "s" };
        let _ = writeln!(
            out,
            "{:<36}  {:>4} mention{plural}  [{}]",
            entity.display, entity.mentions_count, entity.kind
        );
        for mention in &entity.mentions {
            if let Some(date) = &mention.event_date {
                let _ = writeln!(out, "  {date}  {}:{}", mention.path, mention.line);
            } else {
                let _ = writeln!(out, "  {}:{}", mention.path, mention.line);
            }
        }
    }
    out
}

/// Renders corpus-weighted topics as aligned plain text.
fn render_topics_text(topics: &[TopicSummary]) -> String {
    let mut out = String::new();
    for topic in topics {
        let plural = if topic.pages == 1 { "" } else { "s" };
        let _ = writeln!(
            out,
            "{:<28}  {:>6.3}  ({} occ, {} page{plural})",
            topic.term, topic.score, topic.occurrences, topic.pages
        );
    }
    out
}

/// Builds the JSON document for `wiki map --entities --json` / `--entity`.
fn entities_document(entities: &[EntitySummary]) -> Vec<Value> {
    entities
        .iter()
        .map(|entity| {
            let mentions = entity
                .mentions
                .iter()
                .map(|m| {
                    let mut fields = vec![
                        ("path".to_owned(), Value::Str(m.path.clone())),
                        ("line".to_owned(), Value::Int(Int::from(m.line))),
                    ];
                    if let Some(date) = &m.event_date {
                        fields.push(("event_date".to_owned(), Value::Str(date.clone())));
                    }
                    Value::Dict(fields)
                })
                .collect();
            Value::Dict(vec![
                ("kind".to_owned(), Value::Str(entity.kind.clone())),
                (
                    "normalized".to_owned(),
                    Value::Str(entity.normalized.clone()),
                ),
                ("display".to_owned(), Value::Str(entity.display.clone())),
                (
                    "mentions_count".to_owned(),
                    Value::Int(Int::from(entity.mentions_count)),
                ),
                ("mentions".to_owned(), Value::List(mentions)),
            ])
        })
        .collect()
}

/// Builds the JSON document for `wiki map --topics --json`.
fn topics_document(topics: &[TopicSummary]) -> Vec<Value> {
    topics
        .iter()
        .map(|topic| {
            Value::Dict(vec![
                ("term".to_owned(), Value::Str(topic.term.clone())),
                ("score".to_owned(), Value::Float(topic.score)),
                (
                    "occurrences".to_owned(),
                    Value::Int(Int::from(topic.occurrences)),
                ),
                ("pages".to_owned(), Value::Int(Int::from(topic.pages))),
            ])
        })
        .collect()
}
