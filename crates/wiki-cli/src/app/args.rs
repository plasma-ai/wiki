//! The argument types of the command line, and the dispatch of each command.
//!
//! The parser takes what v1's parser takes wherever a script could notice:
//! every option overrides itself, so the last of a repeated option wins;
//! `-h` and `--help` print the same page; a run with no command prints the
//! help page as a usage error; and the version is the bare version. Every
//! help text is v1's, so each is an attribute: clap drops the period that
//! ends v1's sentences from a doc comment's summary.

use clap::ArgAction;
use clap::ColorChoice;
use clap::Parser;
use clap::Subcommand;
use wiki_core::Context;

use crate::app::install;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::probe;
use crate::config::Config;

/// The command line.
#[derive(Debug, Parser)]
#[command(
    name = "wiki",
    about = "Wiki command-line interface.",
    version,
    disable_version_flag = true,
    disable_help_flag = true,
    disable_help_subcommand = true,
    arg_required_else_help = true,
    args_override_self = true,
    color = ColorChoice::Never
)]
pub(crate) struct Cli {
    #[arg(long, action = ArgAction::Version, help = "Show the version and exit.")]
    version: Option<bool>,
    #[arg(short, long, global = true, action = ArgAction::HelpLong, display_order = usize::MAX, help = "Show this message and exit.")]
    help: Option<bool>,
    #[command(subcommand)]
    pub(crate) command: Command,
}

// A variant carries no doc comment: clap would take it over the help written
// on the command's `Args` type.
#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    Install(install::InstallArgs),
    #[command(name = "_probe", hide = true)]
    Probe(probe::ProbeArgs),
}

impl Command {
    /// Returns whether the command is a public one, whose name opens with no
    /// underscore.
    pub(crate) fn is_public(&self) -> bool {
        match self {
            Self::Install(_) => true,
            Self::Probe(_) => false,
        }
    }

    /// Runs the command and returns its outcome.
    pub(crate) fn run(
        &self,
        output: &mut Output,
        config: &Config,
        context: Context<'_>,
    ) -> Result<CommandOutcome, CommandError> {
        match self {
            Self::Install(args) => install::run(output, args, config),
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
}
