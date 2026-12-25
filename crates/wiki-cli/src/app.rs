//! Parse the command line, apply global options and dispatch the command.
//! Stdout carries data. Status, warnings, hints and errors go to stderr.

use std::env;

use clap::error::ErrorKind;
use wiki_core::timing::Timings;

use crate::app::args::Cli;
use crate::app::args::Command;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::config::Config;
use crate::interrupt::Interrupt;

mod args;
mod clock;
mod completion;
mod condense;
mod config;
mod init;
mod install;
mod lint;
mod map;
mod matching;
mod merge;
mod new;
pub(crate) mod outcome;
pub(crate) mod output;
#[cfg(feature = "probe")]
mod probe;
mod read;
mod root;
mod search;
mod threads;
mod update;

/// Make an accidental clock override visible even in quiet mode.
const PINNED_CLOCK_NOTICE: &str =
    "WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.";

/// Handle help, version and usage errors before starting workers or
/// reading the clock. Private commands keep their own exit protocols.
pub(crate) fn run(
    output: &mut Output,
    config: &Config,
    interrupt: &Interrupt,
    timings: Option<&Timings>,
) -> Result<CommandOutcome, CommandError> {
    let cli = match Cli::try_parse_args(env::args_os()) {
        Ok(cli) => cli,
        Err(error) => return answer(output, error),
    };
    output.configure(cli.global.color, cli.global.quiet);
    interrupt.watch().map_err(CommandError::WatchSignals)?;
    // The merge driver runs no parallel work and ignores WIKI_THREADS.
    let pool_warning = if matches!(cli.command, Command::Merge(_)) {
        None
    } else {
        threads::build_pool(config)?
    };
    let pinned = if cli.command.is_public() {
        clock::pinned_now(config)?
    } else {
        None
    };
    if pinned.is_some() {
        output.warning(PINNED_CLOCK_NOTICE)?;
    }
    if let Some(warning) = pool_warning {
        output.warning(&warning)?;
    }
    let context = match timings {
        Some(timings) => interrupt.context().with_timings(timings),
        None => interrupt.context(),
    };
    cli.command.run(output, config, interrupt, context, pinned)
}

/// Print help or the bare version on stdout. Usage errors go to stderr.
fn answer(output: &mut Output, error: clap::Error) -> Result<CommandOutcome, CommandError> {
    let printed = match error.kind() {
        ErrorKind::DisplayHelp => output.data_text(&error.render().to_string()),
        ErrorKind::DisplayVersion => output.data(env!("CARGO_PKG_VERSION")),
        _ => return Err(CommandError::Usage(error)),
    };
    printed.and_then(|()| output.flush())?;
    Ok(CommandOutcome::Success)
}
