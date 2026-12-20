//! wiki's own command line: its arguments, its writer, what a command
//! returns, and one module per command.
//!
//! stdout carries a command's product alone: a page, a map, the lines a
//! search or a check finds, a JSON document. The narration of a command
//! that acts, the notices, warnings and hints and the rest of v1's stderr
//! text go to stderr, and a failure prints as `error:` and its message, with
//! a `hint:` line for each remedy.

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

/// The line a public command opens stderr with while `WIKI_FREEZE_TIME` fixes
/// the clock, so the test switch is never silent in a shell it leaked into.
const PINNED_CLOCK_NOTICE: &str =
    "WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.";

/// Parses the command line and runs the command it names, as v1's command
/// wrapper runs each command.
///
/// What the parser answers itself, help, the version or a usage error, it
/// prints as v1's parser does, and it reads no clock. A command applies the
/// global options to the output, watches for SIGINT, SIGTERM, SIGHUP and
/// SIGQUIT from its start, since v1 reports an interrupt of any command, and
/// builds the engine's thread pool, of the size `WIKI_THREADS` names. A
/// public one then judges `WIKI_FREEZE_TIME` before it does anything else: a
/// set value opens stderr with [`PINNED_CLOCK_NOTICE`], as a warning, and an
/// invalid one is the command's error. A warning that the limit of open
/// files cuts the pool follows. A private command's exit code is its
/// caller's protocol, so it never reads the variable, and the merge driver,
/// which runs no parallel stage, never reads `WIKI_THREADS` either. Where
/// `timings` is given, the engine records the wall time of each stage in
/// it.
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
    let cut = if matches!(cli.command, Command::Merge(_)) {
        None
    } else {
        threads::build_pool(config)?
    };
    if cli.command.is_public() && clock::pinned_now(config)?.is_some() {
        output.warning(PINNED_CLOCK_NOTICE)?;
    }
    if let Some(cut) = cut {
        output.warning(&cut.to_string())?;
    }
    let context = match timings {
        Some(timings) => interrupt.context().with_timings(timings),
        None => interrupt.context(),
    };
    cli.command.run(output, config, interrupt, context)
}

/// Prints what the parser answers for a command line that runs no command:
/// the help page or the bare version on stdout, or, as a usage error, the
/// parser's message.
fn answer(output: &mut Output, error: clap::Error) -> Result<CommandOutcome, CommandError> {
    let printed = match error.kind() {
        ErrorKind::DisplayHelp => output.data_text(&error.render().to_string()),
        ErrorKind::DisplayVersion => output.data(env!("CARGO_PKG_VERSION")),
        _ => return Err(CommandError::Usage(error)),
    };
    printed.and_then(|()| output.flush())?;
    Ok(CommandOutcome::Success)
}
