//! The argument types of the command line, and the dispatch of each command.
//!
//! The parser takes what v1's parser takes wherever a script could notice:
//! every option overrides itself, so the last of a repeated option wins;
//! `-h` and `--help` print the same page; a run with no command prints the
//! help page as a usage error; a short option's value given in its own
//! argument after an `=` keeps the `=`; and the version is the bare version.
//! Beside v1's, it takes the global `--color` and `-q/--quiet`, `-V` for the
//! version and a `help` command. Every help text is v1's, less the period
//! that ends its summary, as clap writes a doc comment's summary; each is an
//! attribute, so the doc comment of an argument type documents the Rust
//! item.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::ffi::OsStringExt as _;

use clap::ArgAction;
use clap::Args;
use clap::ColorChoice;
use clap::CommandFactory as _;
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
    /// Parses the command line `args`, its program's name first, as v1's
    /// parser reads it.
    ///
    /// # Errors
    ///
    /// Returns the parser's error for a command line it does not take, and
    /// for one that asks for help or the version, which it answers itself.
    pub(crate) fn try_parse_args(
        args: impl IntoIterator<Item = OsString>,
    ) -> Result<Self, clap::Error> {
        let mut command = Self::command();
        command.build();
        let args = separate_attached_values(&command, merge_values(args));
        let mut cli = Self::try_parse_from(args)?;
        if let (Command::Map(args), Some(map)) =
            (&mut cli.command, command.find_subcommand_mut("map"))
        {
            args.read_numbers(map)?;
        }
        if let (Command::Search(args), Some(search)) =
            (&mut cli.command, command.find_subcommand_mut("search"))
        {
            args.read_numbers(search)?;
        }
        Ok(cli)
    }
}

/// Returns the command line `args` with each argument that is a short option
/// whose value follows it after an `=`, such as `-l=1:2`, split in two: the
/// option, and the value with its `=`.
///
/// v1's parser reads `=1:2` as the value there, and clap reads `1:2`, with
/// no setting to read it as v1 does; given in an argument of its own, the
/// value is the same to both. An argument that is an option's value, or
/// that follows `--`, is kept whole, as both parsers read it as a value.
fn separate_attached_values(
    root: &clap::Command,
    args: impl IntoIterator<Item = OsString>,
) -> Vec<OsString> {
    let mut command = root;
    let mut separated = Vec::new();
    let mut args = args.into_iter();
    separated.extend(args.next());
    // whether the next argument is an option's value, and whether `--` has
    // ended the options
    let mut value = false;
    let mut ended = false;
    for arg in args {
        let bytes = arg.as_bytes();
        if value || ended {
            value = false;
        } else if bytes == b"--" {
            ended = true;
        } else if let Some(name) = bytes.strip_prefix(b"--") {
            value = !name.contains(&b'=')
                && command.get_arguments().any(|option| {
                    (option.get_long().map(str::as_bytes) == Some(name))
                        && option.get_action().takes_values()
                });
        } else if let Some(letters) = bytes.strip_prefix(b"-").filter(|rest| !rest.is_empty()) {
            match cluster(command, letters) {
                Cluster::Whole => {}
                Cluster::ValueNext => value = true,
                Cluster::ValueAfterEquals(at) => {
                    let (option, rest) = bytes.split_at(at + 1);
                    separated.push(OsString::from_vec(option.to_vec()));
                    separated.push(OsString::from_vec(rest.to_vec()));
                    continue;
                }
            }
        } else if let Some(subcommand) = arg.to_str().and_then(|name| command.find_subcommand(name))
        {
            command = subcommand;
        }
        separated.push(arg);
    }
    separated
}

/// Returns the command line `args` with every argument of `_merge` read as
/// a value, as v1's parser reads it: the first `--` after the command is
/// dropped, and one is put before the arguments.
///
/// `_merge` has no option, and v1's parser keeps an option it does not know
/// as a value, so a pathname that opens with a dash, `-h` among them, is a
/// value; clap would read a help flag there.
fn merge_values(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    let mut args: Vec<OsString> = args.into_iter().collect();
    let command = args
        .iter()
        .skip(1)
        .position(|arg| !arg.as_bytes().starts_with(b"-"))
        .map(|at| at + 1);
    if let Some(at) = command.filter(|&at| args[at] == "_merge") {
        if let Some(end) = args[at + 1..].iter().position(|arg| arg == "--") {
            args.remove(at + 1 + end);
        }
        args.insert(at + 1, OsString::from("--"));
    }
    args
}

/// How a cluster of short options reads.
enum Cluster {
    /// It reads alike to both parsers: its letters are flags, a letter
    /// `command` does not know ends it, or a value follows a letter with no
    /// `=`.
    Whole,
    /// Its last letter takes a value, which is the next argument.
    ValueNext,
    /// The letter at the index takes a value, which follows it after an
    /// `=`.
    ValueAfterEquals(usize),
}

/// Returns how the letters of a cluster of short options, the argument
/// less its `-`, read under `command`: flags up to the first letter that
/// takes a value, which takes the rest of the argument as its value, or
/// the next argument where nothing follows it.
fn cluster(command: &clap::Command, letters: &[u8]) -> Cluster {
    for (index, &letter) in letters.iter().enumerate() {
        let Some(option) = command
            .get_arguments()
            .find(|option| option.get_short() == Some(char::from(letter)))
        else {
            return Cluster::Whole;
        };
        if option.get_action().takes_values() {
            return match &letters[index + 1..] {
                [] => Cluster::ValueNext,
                [b'=', ..] => Cluster::ValueAfterEquals(index + 1),
                _ => Cluster::Whole,
            };
        }
    }
    Cluster::Whole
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
            Self::Merge(_) | Self::Probe(_) => false,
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
            Self::Install(args) => install::run(output, args, config),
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
            Self::Probe(args) => probe::run(output, args, config, context),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::iter;

    use super::*;

    /// Checks that clap accepts the argument definitions.
    #[test]
    fn argument_definitions_are_consistent() {
        Cli::command().debug_assert();
    }

    /// Checks that only a short option whose value follows it after an `=`
    /// is split, with the `=` kept in the value, and that an option's value
    /// and an argument after `--` are kept whole.
    #[test]
    fn a_short_options_value_after_an_equals_sign_is_split_off() {
        let mut command = Cli::command();
        command.build();
        let cases: &[(&[&str], &[&str])] = &[
            (&["read", "p", "-l=1:2"], &["read", "p", "-l", "=1:2"]),
            (&["read", "p", "-c="], &["read", "p", "-c", "="]),
            (
                &["read", "p", "-l", "-w=1:2"],
                &["read", "p", "-l", "-w=1:2"],
            ),
            (
                &["read", "p", "--path", "-l=1:2"],
                &["read", "p", "--path", "-l=1:2"],
            ),
            (&["read", "--", "-l=1:2"], &["read", "--", "-l=1:2"]),
            (&["read", "p", "-l1:2"], &["read", "p", "-l1:2"]),
            (&["read", "p", "-hl=1:2"], &["read", "p", "-hl", "=1:2"]),
            (
                &["read", "p", "--lines=1:2", "-w=0:"],
                &["read", "p", "--lines=1:2", "-w", "=0:"],
            ),
            (&["read", "p", "-x=1"], &["read", "p", "-x=1"]),
            (&["-q", "install", "-p"], &["-q", "install", "-p"]),
        ];
        for (given, split) in cases {
            let args = iter::once("wiki")
                .chain(given.iter().copied())
                .map(OsString::from);
            let expected: Vec<OsString> = iter::once("wiki")
                .chain(split.iter().copied())
                .map(OsString::from)
                .collect();
            assert_eq!(
                separate_attached_values(&command, args),
                expected,
                "{given:?}"
            );
        }
    }
}
