//! The `search` command, with its text and its JSON forms of the pages
//! found, plus opt-in relaxed/disjunctive retrieval and rich evidence output.

use std::fmt::Write as _;
use std::num::NonZeroU64;
use std::num::NonZeroUsize;
use std::path::PathBuf;

use clap::Args;
use clap::ValueEnum;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::evidence::EvidenceHit;
use wiki_core::evidence::enforce_byte_budget;
use wiki_core::notice::Level;
use wiki_core::retrieval;
use wiki_core::retrieval::ExpansionOptions;
use wiki_core::retrieval::PassageSearchOptions;
use wiki_core::retrieval::ResultOrder;
use wiki_core::retrieval::RetrievalUnit;
use wiki_core::retrieval::VersionFilter;
use wiki_core::root::Inside;
use wiki_core::search;
use wiki_core::search::DEFAULT_SNIPPET_TOKENS;
use wiki_core::search::Found;
use wiki_core::search::MAX_SNIPPET_TOKENS;
use wiki_core::search::Query;
use wiki_core::search::QueryMode;
use wiki_core::search::SearchOptions;
use wiki_core::settings::Settings;
use wiki_core::temporal::TimeFilter;
use wiki_core::temporal::parse_as_of_bound;
use wiki_core::temporal::parse_bound;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;
use wiki_pytext::text;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::config::Config;

/// Retrieval granularity flag values for `wiki search --unit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum UnitArg {
    /// Whole-page retrieval against `.wiki/cache/search.v2.db` (default).
    Page,
    /// Sub-document passage retrieval against `.wiki/cache/retrieval.v5.db`.
    Passage,
}

/// Output ordering flag values for `wiki search --order`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum OrderArg {
    /// Highest fused relevance score first (default).
    Relevance,
    /// Select top-K by relevance, then sort chronologically (`earliest -> latest`).
    Chronological,
    /// Relevance-first for direct recall/preferences; chronological for temporal,
    /// ordering, state-update, and multi-event queries.
    Adaptive,
}

/// The arguments of `search`.
#[derive(Debug, Args)]
#[command(
    about = "Search wiki pages through ranked full-text retrieval",
    long_about = "Search wiki pages through ranked full-text retrieval\n\n\
        The derived FTS5 index refreshes incrementally before each query. Follows \
        the grep convention: a match exits 0, no match prints a notice on stderr \
        and exits 1, and an error (invalid query, no resolvable wiki) exits 2, so \
        scripts should branch on the exit code rather than parse the output."
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "CLI flag struct maps directly to user-facing command-line flags"
)]
pub(crate) struct SearchArgs {
    // The query, the name and the tag are taken as UTF-8, as SQLite and the
    // resolution read them, so one that is not is a usage error (D16).
    #[arg(help = "Terms to search, combined with AND by default")]
    query: String,
    #[arg(help = "Restrict scope to named subtree (relative path)")]
    name: Option<String>,
    // An empty value is taken, so the command refuses it in v1's words.
    #[arg(
        long,
        value_parser = OsStringValueParser::new().map(PathBuf::from),
        help = "Wiki root directory. Defaults to the enclosing wiki root (the \
            ancestor declaring .wiki/settings.json, else the outermost _index.md \
            chain), else {cwd}/wiki/"
    )]
    path: Option<PathBuf>,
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
        help = "Try strict AND first, falling back to stopword-filtered OR on zero hits"
    )]
    relaxed: bool,
    #[arg(
        long,
        help = "Combine query terms with stopword-filtered OR immediately"
    )]
    any: bool,
    #[arg(
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Tokens per snippet or passage window (1-64; defaults to 12)"
    )]
    snippet_tokens: Option<i64>,
    #[arg(
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Internal BM25 candidate pool depth before filtering (at least 1)"
    )]
    candidates: Option<i64>,
    #[arg(
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Extract up to N distinct evidence passages per matching page"
    )]
    passages: Option<i64>,
    #[arg(long, help = "Return the enclosing Markdown section for each hit")]
    section: bool,
    #[arg(
        long,
        help = "Include the nearest enclosing Markdown heading and line number"
    )]
    with_heading: bool,
    #[arg(long, help = "Include page title and event/created/updated metadata")]
    show_meta: bool,
    #[arg(
        long,
        allow_negative_numbers = true,
        value_name = "FLOAT",
        help = "Minimum normalized relevance score in [0.0, 1.0]"
    )]
    min_score: Option<f64>,
    #[arg(
        long,
        value_name = "DATE",
        help = "Include entries on or after this ISO-8601 date or timestamp"
    )]
    after: Option<String>,
    #[arg(
        long,
        value_name = "DATE",
        help = "Include entries strictly before this ISO-8601 date or timestamp"
    )]
    before: Option<String>,
    #[arg(
        long,
        value_name = "TIME",
        help = "Include only versions known by this date or timestamp (uses retrieval v5)"
    )]
    as_of: Option<String>,
    #[arg(
        long,
        value_name = "TIME",
        help = "Include only pages modified on or after this date or timestamp (uses retrieval v5)"
    )]
    changed_since: Option<String>,
    #[arg(
        long,
        help = "Exclude pages explicitly superseded within the active snapshot (uses retrieval v5)"
    )]
    current_only: bool,
    #[arg(
        long,
        value_enum,
        help = "Retrieval unit: whole page (default) or sub-document passage (uses retrieval v5)"
    )]
    unit: Option<UnitArg>,
    #[arg(
        long,
        help = "Enable secondary Porter-stemmed FTS5 retrieval (uses retrieval v5)"
    )]
    stem: bool,
    #[arg(
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Include N adjacent passages before and after each hit (uses retrieval v5)"
    )]
    neighbors: Option<i64>,
    #[arg(
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Bounded structural graph expansion hops (0-2; uses retrieval v5)"
    )]
    hops: Option<i64>,
    #[arg(
        long,
        help = "Include entity co-mention neighbors during graph expansion (uses retrieval v5)"
    )]
    entities: bool,
    #[arg(
        long,
        value_name = "ID",
        help = "Query an immutable retrieval v5 snapshot directly without walking disk"
    )]
    snapshot: Option<String>,
    #[arg(
        long,
        help = "Run single-process strict AND + disjunctive OR passage union (uses retrieval v5)"
    )]
    blend: bool,
    #[arg(
        long,
        help = "Decompose compound queries into lexical facets with submodular coverage (uses retrieval v5)"
    )]
    facets: bool,
    #[arg(
        long,
        help = "Reconstruct complete, speaker-balanced conversational turns around matched spans (uses retrieval v5)"
    )]
    conversation: bool,
    #[arg(
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Maximum character budget per page in --conversation mode (default 4000)"
    )]
    turn_budget: Option<i64>,
    #[arg(
        long,
        value_enum,
        help = "Presentation ordering of selected top-K hits: relevance (default), chronological, or adaptive (uses retrieval v5)"
    )]
    order: Option<OrderArg>,
    #[arg(
        long,
        help = "Attach deterministic relative-date anchors resolved against passage timestamps (uses retrieval v5)"
    )]
    resolve_dates: bool,
    #[arg(
        long,
        help = "Automatically apply explicit historical cutoffs (as of / up to <date>) from the query (uses retrieval v5)"
    )]
    auto_as_of: bool,
    #[arg(
        long,
        help = "Enable IDF-weighted focused turn selection, adaptive mega-session anchors, and multi-window clipping (uses retrieval v5)"
    )]
    focused: bool,
    #[arg(
        long,
        value_name = "DATE",
        help = "Query reference date or timestamp for relative temporal planning (uses retrieval v5)"
    )]
    reference_date: Option<String>,
    #[arg(
        long,
        help = "Enable multi-mode temporal query planning (as of / by / before / on / after / between; uses retrieval v5)"
    )]
    temporal_intent: bool,
    #[arg(
        long,
        help = "Downweight identity-only or graph-only hits lacking requested attribute term support (uses retrieval v5)"
    )]
    support_aware: bool,
    #[arg(
        long,
        help = "Add deterministic budgeted chronological outlines for ordering and summarization queries (uses retrieval v5)"
    )]
    outline: bool,
    #[arg(
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Rank-decayed total character budget across delivered hits in --conversation mode (uses retrieval v5)"
    )]
    context_budget: Option<i64>,
    #[arg(
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Maximum serialized output size in bytes (at least 1)"
    )]
    max_bytes: Option<i64>,
    #[arg(long, help = "Emit structured JSON results")]
    json: bool,
}

/// Runs the `search` command: prints each page the query finds, best first,
/// with its score and a snippet of its body, or with `--json` one object
/// that holds them; no page found is the answer no.
///
/// The options are checked in v1's order, before the wiki is found: an empty
/// `--path`, then `--prefix` given with `--raw`, then the limit and opt-in
/// retrieval bounds. A notice of a warning's level prints on stderr as v1's
/// logging prints it where no handler is set.
pub(crate) fn run(
    output: &mut Output,
    args: &SearchArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    root::refuse_empty_path(args.path.as_deref())?;
    if args.prefix && args.raw {
        return Err(CommandError::ExclusiveOptions {
            first: "--prefix",
            second: "--raw",
        });
    }
    if args.raw && args.relaxed {
        return Err(CommandError::ExclusiveOptions {
            first: "--raw",
            second: "--relaxed",
        });
    }
    if args.raw && args.any {
        return Err(CommandError::ExclusiveOptions {
            first: "--raw",
            second: "--any",
        });
    }
    if args.relaxed && args.any {
        return Err(CommandError::ExclusiveOptions {
            first: "--relaxed",
            second: "--any",
        });
    }
    let limit = parse_positive_u64(args.limit, "--limit")?;
    let candidates = parse_positive_u64(args.candidates, "--candidates")?;
    let passages = parse_positive_usize(args.passages, "--passages")?;
    let turn_budget = parse_positive_usize(args.turn_budget, "--turn-budget")?;
    let context_budget = parse_positive_usize(args.context_budget, "--context-budget")?;
    let max_bytes = parse_positive_usize(args.max_bytes, "--max-bytes")?;
    let snippet_tokens = match args.snippet_tokens {
        None => DEFAULT_SNIPPET_TOKENS,
        Some(value) if value < 1 => {
            return Err(CommandError::BelowBound {
                option: "--snippet-tokens",
                bound: 1,
            });
        }
        Some(value) if value > i64::from(MAX_SNIPPET_TOKENS) => {
            return Err(CommandError::InvalidOptionValue {
                option: "--snippet-tokens",
                reason: format!("must be <= {MAX_SNIPPET_TOKENS}"),
            });
        }
        Some(value) => u32::try_from(value).expect("validated 1..=64 fits u32"),
    };
    if let Some(score) = args.min_score
        && (!score.is_finite() || !(0.0..=1.0).contains(&score))
    {
        return Err(CommandError::InvalidOptionValue {
            option: "--min-score",
            reason: "must be between 0.0 and 1.0".to_owned(),
        });
    }
    let after = args.after.as_deref().map(parse_bound).transpose()?;
    let before = args.before.as_deref().map(parse_bound).transpose()?;
    let as_of = args.as_of.as_deref().map(parse_as_of_bound).transpose()?;
    let changed_since = args.changed_since.as_deref().map(parse_bound).transpose()?;
    let reference_date = args
        .reference_date
        .as_deref()
        .map(parse_bound)
        .transpose()?;
    let neighbors = match args.neighbors {
        None => 0_usize,
        Some(value) if value < 0 => {
            return Err(CommandError::BelowBound {
                option: "--neighbors",
                bound: 0,
            });
        }
        Some(value) => usize::try_from(value).expect("non-negative i64 fits usize"),
    };
    let hops = match args.hops {
        None => 0_u8,
        Some(value) if value < 0 => {
            return Err(CommandError::BelowBound {
                option: "--hops",
                bound: 0,
            });
        }
        Some(value) if value > 2 => {
            return Err(CommandError::InvalidOptionValue {
                option: "--hops",
                reason: "must be <= 2".to_owned(),
            });
        }
        Some(value) => u8::try_from(value).expect("validated 0..=2 fits u8"),
    };

    let mode = if args.any {
        QueryMode::Any
    } else if args.relaxed {
        QueryMode::Relaxed
    } else {
        QueryMode::All
    };
    let unit = match args.unit.unwrap_or(UnitArg::Page) {
        UnitArg::Page => RetrievalUnit::Page,
        UnitArg::Passage => RetrievalUnit::Passage,
    };
    let options = SearchOptions {
        mode,
        snippet_tokens,
        candidates,
        passages,
        section: args.section,
        min_score: args.min_score,
        time: TimeFilter { after, before },
    };

    let resolved = root::resolve(
        output,
        config,
        args.path.as_deref(),
        Inside::Resolve,
        context,
    )?;
    let links = TrackedLinks::new(&config.git, context);
    root::refuse_linked(
        config,
        args.path.as_deref(),
        &resolved.root,
        Writes::Index,
        &links,
    )?;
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

    let order = match args.order.unwrap_or(OrderArg::Relevance) {
        OrderArg::Relevance => ResultOrder::Relevance,
        OrderArg::Chronological => ResultOrder::Chronological,
        OrderArg::Adaptive => ResultOrder::Adaptive,
    };
    let use_retrieval_v5 = unit == RetrievalUnit::Passage
        || args.stem
        || args.neighbors.is_some()
        || args.hops.is_some()
        || args.entities
        || as_of.is_some()
        || changed_since.is_some()
        || args.current_only
        || args.snapshot.is_some()
        || args.blend
        || args.facets
        || args.conversation
        || turn_budget.is_some()
        || order != ResultOrder::Relevance
        || args.resolve_dates
        || args.auto_as_of
        || args.focused
        || reference_date.is_some()
        || args.temporal_intent
        || args.support_aware
        || args.outline
        || context_budget.is_some();

    let evidence_mode = use_retrieval_v5
        || args.passages.is_some()
        || args.section
        || args.with_heading
        || args.show_meta
        || max_bytes.is_some();

    if evidence_mode {
        let Run { result, notices } = if use_retrieval_v5 {
            let passage_options = PassageSearchOptions {
                mode,
                candidates,
                passages,
                neighbors,
                stem: args.stem,
                min_score: args.min_score,
                version: VersionFilter {
                    time: TimeFilter { after, before },
                    as_of,
                    changed_since,
                    current_only: args.current_only,
                },
                expansion: ExpansionOptions {
                    hops,
                    entities: args.entities,
                    ..ExpansionOptions::default()
                },
                snapshot: args.snapshot.clone(),
                blend: args.blend,
                facets: args.facets,
                conversation: args.conversation,
                turn_budget,
                // When `--max-bytes` is also active, defer chronological/adaptive
                // presentation sorting until after relevance-ordered byte budgeting
                // while keeping `order` intact so retrieval scoring (e.g. current-state
                // recency tie-breaking) behaves identically.
                order,
                resolve_dates: args.resolve_dates,
                auto_as_of: args.auto_as_of,
                focused: args.focused,
                reference_date,
                temporal_intent: args.temporal_intent,
                support_aware: args.support_aware,
                outline: args.outline,
                context_budget,
                defer_sort: max_bytes.is_some(),
            };
            retrieval::search_passages(
                &mut listing,
                &settings,
                &query,
                name,
                limit,
                &passage_options,
                context,
            )
        } else {
            search::search_evidence(
                &mut listing,
                &settings,
                &query,
                name,
                limit,
                &options,
                context,
            )
        };
        for notice in notices {
            if notice.level() == Level::Warning {
                output.event(&notice)?;
            }
        }
        let report = result?;
        let dump_options = DumpOptions {
            indent: Some(2),
            ensure_ascii: false,
            ..DumpOptions::default()
        };
        let (mut hits, truncated) = match max_bytes {
            Some(budget) => enforce_byte_budget(report.hits, budget.get(), |slice, is_trunc| {
                if args.json {
                    let payload = json::dumps(
                        &evidence_document(
                            slice,
                            report.candidates,
                            report.mode_used,
                            is_trunc,
                            args.with_heading,
                            args.show_meta,
                        ),
                        dump_options,
                    );
                    payload.len() + 1
                } else {
                    render_evidence_text(slice, args.with_heading, args.show_meta).len()
                }
            }),
            None => (report.hits, false),
        };
        let has_explicit_time =
            after.is_some() || before.is_some() || as_of.is_some() || changed_since.is_some();
        let deferred_intent = if max_bytes.is_some()
            && order == ResultOrder::Adaptive
            && args.temporal_intent
            && !has_explicit_time
            && !args.raw
        {
            wiki_core::temporal::extract_temporal_intent(&args.query, reference_date)
        } else {
            None
        };
        if max_bytes.is_some()
            && (order == ResultOrder::Chronological
                || (order == ResultOrder::Adaptive
                    && retrieval::should_order_chronologically(
                        &args.query,
                        deferred_intent.as_ref(),
                    )))
        {
            retrieval::sort_hits_chronologically(&mut hits);
        }
        if args.json {
            let doc = evidence_document(
                &hits,
                report.candidates,
                report.mode_used,
                truncated,
                args.with_heading,
                args.show_meta,
            );
            output.data(&json::dumps(&doc, dump_options))?;
        } else {
            let rendered = render_evidence_text(&hits, args.with_heading, args.show_meta);
            if !rendered.is_empty() {
                output.data_text(&rendered)?;
            }
        }
        if hits.is_empty() {
            output.notice("No matches found.")?;
            return Ok(CommandOutcome::Negative);
        }
        return Ok(CommandOutcome::Success);
    }

    let Run { result, notices } = search::search_with_options(
        &mut listing,
        &settings,
        &query,
        name,
        limit,
        &options,
        context,
    );
    for notice in notices {
        if notice.level() == Level::Warning {
            output.event(&notice)?;
        }
    }
    let found = result?;
    // With `--json`, stdout holds one document whatever the outcome, so a
    // program reads no page found as an empty list of results.
    if args.json {
        let options = DumpOptions {
            indent: Some(2),
            ensure_ascii: false,
            ..DumpOptions::default()
        };
        output.data(&json::dumps(&document(&found), options))?;
    } else {
        for page in &found {
            output.data(&format!(
                "{:>7.3}  {}\n         {}",
                page.score, page.path, page.snippet
            ))?;
        }
    }
    // grep's convention: no page found is the answer no, told on stderr.
    if found.is_empty() {
        output.notice("No matches found.")?;
        return Ok(CommandOutcome::Negative);
    }
    Ok(CommandOutcome::Success)
}

/// Validates an optional positive `i64` option as `NonZeroU64`.
fn parse_positive_u64(
    value: Option<i64>,
    option: &'static str,
) -> Result<Option<NonZeroU64>, CommandError> {
    match value {
        None => Ok(None),
        Some(raw) => Ok(Some(
            u64::try_from(raw)
                .ok()
                .and_then(NonZeroU64::new)
                .ok_or(CommandError::BelowBound { option, bound: 1 })?,
        )),
    }
}

/// Validates an optional positive `i64` option as `NonZeroUsize`.
fn parse_positive_usize(
    value: Option<i64>,
    option: &'static str,
) -> Result<Option<NonZeroUsize>, CommandError> {
    match value {
        None => Ok(None),
        Some(raw) => Ok(Some(
            usize::try_from(raw)
                .ok()
                .and_then(NonZeroUsize::new)
                .ok_or(CommandError::BelowBound { option, bound: 1 })?,
        )),
    }
}

/// Returns the JSON document of the pages `found`, shaped as `lint --json`'s:
/// the list of results, each with the page's path, its snippet and its
/// score, and the count of them.
fn document(found: &[Found]) -> Value {
    let results = found
        .iter()
        .map(|page| {
            Value::Dict(vec![
                ("path".to_owned(), Value::Str(page.path.clone())),
                ("snippet".to_owned(), Value::Str(page.snippet.clone())),
                ("score".to_owned(), Value::Float(page.score)),
            ])
        })
        .collect();
    Value::Dict(vec![
        ("results".to_owned(), Value::List(results)),
        (
            "summary".to_owned(),
            Value::Dict(vec![(
                "results".to_owned(),
                Value::Int(Int::from(found.len())),
            )]),
        ),
    ])
}

/// Returns the enhanced evidence JSON document with metadata, source spans,
/// passages, and summary fields.
fn evidence_document(
    hits: &[EvidenceHit],
    candidates: usize,
    mode_used: QueryMode,
    truncated: bool,
    with_heading: bool,
    show_meta: bool,
) -> Value {
    let results = hits
        .iter()
        .map(|hit| {
            let mut fields = vec![
                ("path".to_owned(), Value::Str(hit.path.clone())),
                ("score".to_owned(), Value::Float(hit.score)),
                (
                    "normalized_score".to_owned(),
                    Value::Float(hit.normalized_score),
                ),
            ];
            if show_meta {
                let mut meta_fields =
                    vec![("title".to_owned(), Value::Str(hit.meta.title.clone()))];
                if let Some(date) = &hit.meta.event_date {
                    meta_fields.push(("event_date".to_owned(), Value::Str(date.clone())));
                }
                if let Some(ts) = hit.meta.event_at {
                    meta_fields.push(("event_at".to_owned(), Value::Int(Int::from(ts))));
                }
                if let Some(ts) = hit.meta.created_at {
                    meta_fields.push(("created_at".to_owned(), Value::Int(Int::from(ts))));
                }
                if let Some(ts) = hit.meta.updated_at {
                    meta_fields.push(("updated_at".to_owned(), Value::Int(Int::from(ts))));
                }
                fields.push(("meta".to_owned(), Value::Dict(meta_fields)));
            }
            let passages = hit
                .passages
                .iter()
                .map(|passage| {
                    let mut p_fields = vec![
                        (
                            "line_start".to_owned(),
                            Value::Int(Int::from(passage.span.line_start)),
                        ),
                        (
                            "line_end".to_owned(),
                            Value::Int(Int::from(passage.span.line_end)),
                        ),
                        (
                            "byte_start".to_owned(),
                            Value::Int(Int::from(passage.span.byte_start)),
                        ),
                        (
                            "byte_end".to_owned(),
                            Value::Int(Int::from(passage.span.byte_end)),
                        ),
                    ];
                    if with_heading {
                        if let Some(heading) = &passage.heading {
                            p_fields.push(("heading".to_owned(), Value::Str(heading.clone())));
                        }
                        if let Some(h_line) = passage.heading_line {
                            p_fields
                                .push(("heading_line".to_owned(), Value::Int(Int::from(h_line))));
                        }
                    }
                    if let Some(date) = &passage.event_date {
                        p_fields.push(("event_date".to_owned(), Value::Str(date.clone())));
                    }
                    if let Some(field) = &passage.match_field {
                        p_fields.push(("match_field".to_owned(), Value::Str(field.clone())));
                    }
                    if let Some(role) = &passage.role {
                        p_fields.push(("role".to_owned(), Value::Str(role.clone())));
                    }
                    if !passage.resolved_dates.is_empty() {
                        let anchors = passage
                            .resolved_dates
                            .iter()
                            .map(|anchor| {
                                Value::Dict(vec![
                                    ("phrase".to_owned(), Value::Str(anchor.phrase.clone())),
                                    ("date".to_owned(), Value::Str(anchor.date.clone())),
                                ])
                            })
                            .collect();
                        p_fields.push(("resolved_dates".to_owned(), Value::List(anchors)));
                    }
                    p_fields.push(("text".to_owned(), Value::Str(passage.text.clone())));
                    Value::Dict(p_fields)
                })
                .collect();
            fields.push(("passages".to_owned(), Value::List(passages)));
            Value::Dict(fields)
        })
        .collect();
    Value::Dict(vec![
        ("results".to_owned(), Value::List(results)),
        (
            "summary".to_owned(),
            Value::Dict(vec![
                ("results".to_owned(), Value::Int(Int::from(hits.len()))),
                ("candidates".to_owned(), Value::Int(Int::from(candidates))),
                ("mode".to_owned(), Value::Str(mode_used.as_str().to_owned())),
                ("truncated".to_owned(), Value::Bool(truncated)),
            ]),
        ),
    ])
}

/// Renders rich evidence hits in readable plain text.
fn render_evidence_text(hits: &[EvidenceHit], with_heading: bool, show_meta: bool) -> String {
    let mut out = String::new();
    for hit in hits {
        let _ = write!(out, "{:>7.3}  {}", hit.score, hit.path);
        if show_meta {
            if let Some(date) = &hit.meta.event_date {
                let _ = write!(out, "  [{date}]");
            }
            if !hit.meta.title.is_empty() {
                let _ = write!(out, "  {}", hit.meta.title);
            }
        }
        out.push('\n');
        for passage in &hit.passages {
            let _ = write!(
                out,
                "         L{}-{}",
                passage.span.line_start, passage.span.line_end
            );
            if let Some(field) = &passage.match_field {
                let _ = write!(out, " ({field})");
            }
            if let Some(date) = &passage.event_date {
                let _ = write!(out, " [{date}]");
            }
            if with_heading && let Some(heading) = &passage.heading {
                if let Some(h_line) = passage.heading_line {
                    let _ = write!(out, "  {h_line}: {heading}");
                } else {
                    let _ = write!(out, "  {heading}");
                }
            }
            out.push('\n');
            for line in text::split_lines(&passage.text) {
                let _ = writeln!(out, "         {line}");
            }
        }
    }
    out
}
