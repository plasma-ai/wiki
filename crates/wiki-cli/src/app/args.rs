//! The argument types of the command line, and the dispatch of each command.
//!
//! The parser takes what v1's parser takes wherever a script could notice:
//! every option overrides itself, so the last of a repeated option wins;
//! `-h` and `--help` print the same page; a run with no command prints the
//! help page as a usage error; and the version is the bare version. It
//! departs from v1's in an option's value: a value given in the next
//! argument that opens with a dash is read as an option, so the option is
//! missing its value, except where such a value has a meaning (a slice of
//! `read`, the text of `new --desc` and `--content`, and a negative
//! `map --desc-limit`); a short option's value after an `=`, as in
//! `-l=1:2`, is the text after the `=`; and each number is clap's.
//! Beside v1's, it takes the global `--color` and `-q/--quiet`, `-V` for the
//! version and a `help` command. Help text lives in attributes so the doc
//! comment of an argument type documents the Rust item.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt as _;

use clap::ArgAction;
use clap::Args;
use clap::ColorChoice;
use clap::Parser;
use clap::Subcommand;
use wiki_core::Context;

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
    /// Parses the command line `args`, its program's name first.
    ///
    /// # Errors
    ///
    /// Returns the parser's error for a command line it does not take, and
    /// for one that asks for help or the version, which it answers itself.
    pub(crate) fn try_parse_args(
        args: impl IntoIterator<Item = OsString>,
    ) -> Result<Self, clap::Error> {
        Self::try_parse_from(merge_values(args))
    }
}

/// The global options that take their value in the next argument.
const VALUED_GLOBALS: &[&str] = &["--color"];

/// Treats all five merge operands as values. When an extra separator is
/// present, consume it. With exactly five operands, even `--` is a name.
///
/// `_merge` has no option, and v1's parser keeps an option it does not know
/// as a value, so a pathname that opens with a dash, `-h` among them, is a
/// value; clap would read a help flag there. The command is the first
/// argument that opens with no dash and is no global option's value, as
/// `never` is in `--color never`.
fn merge_values(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    let mut args: Vec<OsString> = args.into_iter().collect();
    let mut command = None;
    let mut at = 1;
    while let Some(arg) = args.get(at) {
        if !arg.as_bytes().starts_with(b"-") {
            command = Some(at);
            break;
        }
        at += if VALUED_GLOBALS.iter().any(|option| arg == option) {
            2
        } else {
            1
        };
    }
    if let Some(at) = command.filter(|&at| args[at] == "_merge") {
        let operands = &args[at + 1..];
        if operands.len() == 6
            && let Some(end) = operands.iter().position(|arg| arg == "--")
        {
            args.remove(at + 1 + end);
        }
        args.insert(at + 1, OsString::from("--"));
    }
    args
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
    ) -> Result<CommandOutcome, CommandError> {
        match self {
            Self::Install(args) => install::run(output, args, config, context),
            Self::Init(args) => init::run(output, args, config, context),
            Self::Config(args) => config::run(output, args, config, context),
            Self::Read(args) => read::run(output, args, config, context),
            Self::Search(args) => search::run(output, args, config, context),
            Self::Match(args) => matching::run(output, args, config, context),
            Self::Update(args) => update::run(output, args, config, interrupt, context),
            Self::New(args) => new::run(output, args, config, interrupt, context),
            Self::Lint(args) => lint::run(output, args, config, interrupt, context),
            Self::Map(args) => map::run(output, args, config, context),
            Self::Completion(args) => completion::run(output, args),
            Self::Merge(args) => merge::run(output, args, config, context),
            #[cfg(feature = "probe")]
            Self::Probe(args) => probe::run(output, args, config, context),
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::*;

    /// Checks that clap accepts the argument definitions.
    #[test]
    fn argument_definitions_are_consistent() {
        Cli::command().debug_assert();
    }

    /// Checks that the lookup of the merge command knows every global
    /// option whose value could be mistaken for the command name.
    #[test]
    fn each_valued_global_is_listed() {
        let mut valued = Vec::new();
        for arg in Cli::command()
            .get_arguments()
            .filter(|arg| arg.is_global_set() && arg.get_action().takes_values())
        {
            for long in arg.get_long_and_visible_aliases().unwrap_or_default() {
                valued.push(format!("--{long}"));
            }
            for short in arg.get_short_and_visible_aliases().unwrap_or_default() {
                valued.push(format!("-{short}"));
            }
        }
        assert_eq!(valued, VALUED_GLOBALS);
    }
}
