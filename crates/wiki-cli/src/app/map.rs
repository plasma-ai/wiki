//! The `map` command, with v1's reading of its options: the pairs of flags,
//! the numbers and the list of categories.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;

use clap::Args;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use clap::error::ErrorKind;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::map;
use wiki_core::map::DescLimit;
use wiki_core::map::MapOptions;
use wiki_core::root::Inside;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_pytext::codec;
use wiki_pytext::repr;
use wiki_pytext::text;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::read;
use crate::app::root;
use crate::config::Config;

/// The arguments of `map`.
#[derive(Debug, Args)]
#[command(
    about = "Print a compact tree overview of the wiki.",
    long_about = "Print a compact tree overview of the wiki.\n\n\
        --stat sizes the dump instead of printing it -- the cheap probe before \
        dumping a large wiki."
)]
pub(crate) struct MapArgs {
    // The name is taken as UTF-8, as the resolution reads it, so a name
    // that is not is a usage error where v1 resolves it (D16).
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
    // Each number is read once the parse has kept the last value given, as
    // v1's parser converts only that one (`MapArgs::read_numbers`).
    #[arg(
        long,
        allow_hyphen_values = true,
        value_name = "INTEGER",
        help = "Maximum tree depth (0 means top-level only)."
    )]
    depth: Option<OsString>,
    #[arg(skip)]
    depth_number: Option<i64>,
    // Each pair of flags is two options, each with the help of v1's one
    // option for the pair; the last given wins, as in v1.
    // clap prints no default for a flag, so the default of each pair is
    // part of its first flag's help, as v1 prints it.
    #[arg(
        long,
        overrides_with = "no_desc",
        help = "Show descriptions from parent index.  [default: desc]"
    )]
    desc: bool,
    #[arg(
        long,
        overrides_with = "desc",
        help = "Show descriptions from parent index."
    )]
    no_desc: bool,
    #[arg(
        long,
        allow_hyphen_values = true,
        value_name = "INTEGER",
        help = "Max characters per description (defaults to the map.desc_limit \
            setting, else untruncated); -1 disables truncation."
    )]
    desc_limit: Option<OsString>,
    #[arg(skip)]
    desc_limit_number: Option<i64>,
    #[arg(
        long,
        allow_hyphen_values = true,
        help = "Comma-separated categories (empty string for uncategorized only)."
    )]
    category: Option<OsString>,
    #[arg(
        long,
        overrides_with = "no_markdown",
        help = "Show only markdown or non-markdown entries (folders always shown)."
    )]
    markdown: bool,
    #[arg(
        long,
        overrides_with = "markdown",
        help = "Show only markdown or non-markdown entries (folders always shown)."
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
        help = "Show word counts -- \"(page)\" for a page, \"(page/tree)\" for a \
            folder (its index and its whole subtree), k/m-abbreviated past a \
            thousand; cached under .wiki/cache/."
    )]
    no_words: bool,
    #[arg(
        long,
        help = "Print a one-line size summary of the rendered tree (lines, chars, \
            words) instead of the tree itself."
    )]
    stat: bool,
}

impl MapArgs {
    /// Reads the values the parse kept for `--depth` and `--desc-limit` as
    /// numbers, as v1's parser converts the last value of each, before the
    /// command runs.
    ///
    /// # Errors
    ///
    /// Returns a usage error of `command`, the `map` command, for a value
    /// that is no number of the form v1 takes.
    pub(crate) fn read_numbers(&mut self, command: &mut clap::Command) -> Result<(), clap::Error> {
        self.depth_number = number(command, "--depth", self.depth.as_deref())?;
        self.desc_limit_number = number(command, "--desc-limit", self.desc_limit.as_deref())?;
        Ok(())
    }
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
    root::refuse_empty_path(args.path.as_deref())?;
    if args.depth_number.is_some_and(|depth| depth < 0) {
        return Err(CommandError::BelowBound {
            option: "--depth",
            bound: 0,
        });
    }
    if args.desc_limit_number.is_some_and(|limit| limit < -1) {
        return Err(CommandError::BelowBound {
            option: "--desc-limit",
            bound: -1,
        });
    }
    let depth = args.depth_number.map(|depth| {
        u64::try_from(depth).expect("a depth that passed its check should not be negative")
    });
    let desc_limit = args
        .desc_limit_number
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
    let name = args.name.as_deref().unwrap_or_default();
    let Run { result, notices } = map::map(&mut listing, &settings, name, &options, context);
    for notice in notices {
        output.notice(&notice.description())?;
    }
    let map = result?;
    if args.stat {
        output.data(&summary(&map.text))?;
        return Ok(CommandOutcome::Success);
    }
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

/// Reads `value`, where `option` is given, as a number, as v1's `parse_int`
/// does.
///
/// # Errors
///
/// Returns a usage error of `command` that holds [`NotAnIntegerError`] for
/// a value that is no number of the form.
pub(crate) fn number(
    command: &mut clap::Command,
    option: &str,
    value: Option<&OsStr>,
) -> Result<Option<i64>, clap::Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    match read::parse_int(value.as_bytes()) {
        Some(number) => Ok(Some(number)),
        None => {
            let message = format!(
                "invalid value '{}' for '{option} <INTEGER>': {}",
                value.to_string_lossy(),
                NotAnIntegerError(value.to_owned())
            );
            Err(clap::Error::raw(ErrorKind::ValueValidation, message).format(command))
        }
    }
}

/// A value of a number option that is no number of the form v1 takes, in
/// v1's words.
#[derive(Debug, thiserror::Error)]
#[error(
    "{} is not a valid integer.",
    repr::py_repr_code_points(codec::decode_surrogateescape(.0.as_bytes()))
)]
struct NotAnIntegerError(OsString);

/// Returns what a pair of flags says: yes for the first, no for the second,
/// and nothing for neither; the last of them given wins.
fn flag(yes: bool, no: bool) -> Option<bool> {
    match (yes, no) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    }
}

/// Returns v1's one-line size of the tree `text`: its lines, its characters
/// and its words, each with the plural where it is not one.
fn summary(text: &str) -> String {
    let lines = text::splitlines(text).count();
    let chars = text::len(text);
    let words = text::split(text).count();
    let plural = |count: usize| if count == 1 { "" } else { "s" };
    format!(
        "{lines} line{}, {chars} char{}, {words} word{}",
        plural(lines),
        plural(chars),
        plural(words)
    )
}
