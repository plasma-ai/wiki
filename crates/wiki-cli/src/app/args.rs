//! Argument parsing and command dispatch.
//!
//! Repeated options take their last value. Both help flags show long help.
//! Commands that accept a leading dash in a value opt in on the argument.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt as _;

use clap::ArgAction;
use clap::Args;
use clap::ColorChoice;
use clap::Parser;
use clap::Subcommand;
use wiki_core::Context;
use wiki_core::temporal::ParseDateError;
use wiki_core::temporal::TimeFilter;
use wiki_core::temporal::parse_bound;

use crate::app::completion;
use crate::app::config;
use crate::app::init;
use crate::app::install;
use crate::app::lint;
use crate::app::map;
use crate::app::matching;
use crate::app::merge;
use crate::app::new;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
#[cfg(feature = "probe")]
use crate::app::probe;
use crate::app::read;
use crate::app::search;
use crate::app::update;
use crate::config::Config;
use crate::interrupt::Interrupt;

/// The command line.
#[derive(Debug, Parser)]
#[command(
    name = "wiki",
    about = "Wiki command-line interface",
    version,
    disable_version_flag = true,
    disable_help_flag = true,
    arg_required_else_help = true,
    args_override_self = true,
    color = ColorChoice::Never
)]
pub(crate) struct Cli {
    #[arg(short = 'V', long, action = ArgAction::Version, help = "Show the version and exit")]
    version: Option<bool>,
    #[arg(short, long, global = true, action = ArgAction::HelpLong, display_order = usize::MAX, help = "Show this message and exit")]
    help: Option<bool>,
    #[command(flatten)]
    pub(crate) global: GlobalArgs,
    #[command(subcommand)]
    pub(crate) command: Command,
}

// A doc comment here would replace the help of the command it is flattened
// into.
#[derive(Debug, Args)]
#[command(next_help_heading = "Global Options")]
pub(crate) struct GlobalArgs {
    #[arg(
        long,
        global = true,
        value_name = "WHEN",
        default_value_t = ColorChoice::Auto,
        help = "Control when output is colored"
    )]
    pub(crate) color: ColorChoice,
    #[arg(short, long, global = true, help = "Print no status messages or hints")]
    pub(crate) quiet: bool,
}

impl Cli {
    /// Parses arguments starting with the program name.
    ///
    /// # Errors
    ///
    /// Returns a clap error for invalid arguments, help or version requests.
    pub(crate) fn try_parse_args(
        args: impl IntoIterator<Item = OsString>,
    ) -> Result<Self, clap::Error> {
        Self::try_parse_from(merge_values(args))
    }
}

/// Find the command by argument shape alone. Leave validation to the full
/// parser. Even an invalid color must not turn a Git filename into a help
/// request that exits successfully without merging.
fn merge_command(args: &[OsString]) -> Option<usize> {
    if !args.iter().any(|arg| arg == "_merge") {
        return None;
    }
    let globals = GlobalArgs::augment_args(clap::Command::new("wiki"));
    let mut words = args.iter().enumerate().skip(1);
    while let Some((at, word)) = words.next() {
        if !word.as_bytes().starts_with(b"-") {
            return (word == "_merge").then_some(at);
        }
        if globals.get_arguments().any(|arg| {
            arg.get_action().takes_values()
                && (arg
                    .get_long()
                    .is_some_and(|name| word == format!("--{name}").as_str())
                    || arg
                        .get_short()
                        .is_some_and(|name| word == format!("-{name}").as_str()))
        }) {
            words.next()?;
        }
    }
    None
}

/// Force clap to treat all Git operands as values, even `--help`.
fn merge_values(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    let mut args: Vec<_> = args.into_iter().collect();
    let Some(command) = merge_command(&args) else {
        return args;
    };

    // Git supplies %O %A %B %L %P. Only an extra `--` is a separator.
    const OPERANDS: usize = 5;
    let first = command + 1;
    let operands = &args[first..];
    if operands.len() == OPERANDS + 1
        && let Some(end) = operands.iter().position(|arg| arg == "--")
    {
        args.remove(first + end);
    }
    args.insert(first, OsString::from("--"));
    args
}

/// Parse the lower bound first so commands agree which error to report.
pub(crate) fn time_filter(
    after: Option<&str>,
    before: Option<&str>,
) -> Result<TimeFilter, ParseDateError> {
    Ok(TimeFilter {
        after: after.map(parse_bound).transpose()?,
        before: before.map(parse_bound).transpose()?,
    })
}

// A variant carries no doc comment: clap would take it over the help written
// on the command's `Args` type.
#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    Install(install::InstallArgs),
    Init(init::InitArgs),
    Config(config::ConfigArgs),
    Read(read::ReadArgs),
    Search(search::SearchArgs),
    Match(matching::MatchArgs),
    Update(update::UpdateArgs),
    New(new::NewArgs),
    Lint(lint::LintArgs),
    Map(map::MapArgs),
    Completion(completion::CompletionArgs),
    #[command(name = "_merge", hide = true)]
    Merge(merge::MergeArgs),
    #[cfg(feature = "probe")]
    #[command(name = "_probe", hide = true)]
    Probe(probe::ProbeArgs),
}

impl Command {
    /// Returns whether the command is a public one, whose name opens with no
    /// underscore.
    pub(crate) fn is_public(&self) -> bool {
        match self {
            Self::Install(_)
            | Self::Init(_)
            | Self::Config(_)
            | Self::Read(_)
            | Self::Search(_)
            | Self::Match(_)
            | Self::Update(_)
            | Self::New(_)
            | Self::Lint(_)
            | Self::Map(_)
            | Self::Completion(_) => true,
            Self::Merge(_) => false,
            #[cfg(feature = "probe")]
            Self::Probe(_) => false,
        }
    }

    /// Runs the command and returns its outcome.
    pub(crate) fn run(
        &self,
        output: &mut Output,
        config: &Config,
        interrupt: &Interrupt,
        context: Context<'_>,
        pinned: Option<i64>,
    ) -> Result<CommandOutcome, CommandError> {
        match self {
            Self::Install(args) => install::run(output, args, config, context),
            Self::Init(args) => init::run(output, args, config, context, pinned),
            Self::Config(args) => config::run(output, args, config, context),
            Self::Read(args) => read::run(output, args, config, context),
            Self::Search(args) => search::run(output, args, config, context),
            Self::Match(args) => matching::run(output, args, config, context),
            Self::Update(args) => update::run(output, args, config, interrupt, context, pinned),
            Self::New(args) => new::run(output, args, config, interrupt, context, pinned),
            Self::Lint(args) => lint::run(output, args, config, interrupt, context, pinned),
            Self::Map(args) => map::run(output, args, config, context),
            Self::Completion(args) => completion::run(output, args),
            Self::Merge(args) => merge::run(output, args, config, context),
            #[cfg(feature = "probe")]
            Self::Probe(args) => probe::run(output, args, config, context),
        }
    }
}
