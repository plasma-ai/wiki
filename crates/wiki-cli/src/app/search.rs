//! The `search` command, with its text and its JSON forms of the pages
//! found.

use std::ffi::OsString;
use std::num::NonZeroU64;
use std::path::PathBuf;

use clap::Args;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::notice::Level;
use wiki_core::root::Inside;
use wiki_core::search;
use wiki_core::search::Found;
use wiki_core::search::Query;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;

use crate::app::map;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::config::Config;

/// The arguments of `search`.
#[derive(Debug, Args)]
#[command(
    about = "Search wiki pages through ranked full-text retrieval.",
    long_about = "Search wiki pages through ranked full-text retrieval.\n\n\
        The derived FTS5 index refreshes incrementally before each query. Follows \
        the grep convention: a match exits 0, no match prints a notice on stderr \
        and exits 1, and an error (invalid query, no resolvable wiki) exits 2, so \
        scripts should branch on the exit code rather than parse the output."
)]
pub(crate) struct SearchArgs {
    // The query, the name and the tag are taken as UTF-8, as SQLite and the
    // resolution read them, so one that is not is a usage error (D16).
    #[arg(help = "Terms to search, combined with AND by default.")]
    query: String,
    #[arg(help = "Restrict scope to named subtree (relative path).")]
    name: Option<String>,
    // An empty value is taken, so the command refuses it in v1's words.
    #[arg(
        long,
        allow_hyphen_values = true,
        value_parser = OsStringValueParser::new().map(PathBuf::from),
        help = "Wiki root directory. Defaults to the enclosing wiki root (the \
            ancestor declaring .wiki/settings.json, else the outermost _index.md \
            chain), else {cwd}/wiki/."
    )]
    path: Option<PathBuf>,
    // The number is read once the parse has kept the last value given, as
    // v1's parser converts only that one (`SearchArgs::read_numbers`).
    #[arg(
        long,
        allow_hyphen_values = true,
        value_name = "INTEGER",
        help = "Maximum number of ranked pages to return (at least 1; defaults to 10)."
    )]
    limit: Option<OsString>,
    #[arg(skip)]
    limit_number: Option<i64>,
    #[arg(
        long,
        allow_hyphen_values = true,
        help = "Require a frontmatter tag token."
    )]
    tag: Option<String>,
    #[arg(long, help = "Treat the final query term as a prefix.")]
    prefix: bool,
    #[arg(long, help = "Interpret the query as raw FTS5 syntax.")]
    raw: bool,
    #[arg(long, help = "Emit structured JSON results.")]
    json: bool,
}

impl SearchArgs {
    /// Reads the value the parse kept for `--limit` as a number, as v1's
    /// parser converts the last value given, before the command runs.
    ///
    /// # Errors
    ///
    /// Returns a usage error of `command`, the `search` command, for a value
    /// that is no number of the form v1 takes.
    pub(crate) fn read_numbers(&mut self, command: &mut clap::Command) -> Result<(), clap::Error> {
        self.limit_number = map::number(command, "--limit", self.limit.as_deref())?;
        Ok(())
    }
}

/// Runs the `search` command: prints each page the query finds, best first,
/// with its score and a snippet of its body, or with `--json` one object
/// that holds them; no page found is the answer no.
///
/// The options are checked in v1's order, before the wiki is found: an empty
/// `--path`, then `--prefix` given with `--raw`, then the limit. A notice of
/// a warning's level prints on stderr as v1's logging prints it where no
/// handler is set.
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
    let limit = match args.limit_number {
        None => None,
        Some(limit) => Some(u64::try_from(limit).ok().and_then(NonZeroU64::new).ok_or(
            CommandError::BelowBound {
                option: "--limit",
                bound: 1,
            },
        )?),
    };
    let resolved = root::resolve(
        output,
        config,
        args.path.as_deref(),
        Inside::Resolve,
        context,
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
    let Run { result, notices } =
        search::search(&mut listing, &settings, &query, name, limit, context);
    for notice in notices {
        if notice.level() == Level::Warning {
            output.notice(&notice.description())?;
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
