//! wiki's own command line: its arguments, its writer, what a command
//! returns, and one module per command.
//!
//! It prints what v1 prints, in v1's forms, so every byte of a run can be
//! compared with v1's: the product and the narration on stdout, the notices
//! and v1's other stderr text on stderr, and a failure as `Error:` and v1's
//! message.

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
/// prints as v1's parser does, and it reads no clock. A command watches for
/// SIGINT and SIGTERM from its start, since v1 reports an interrupt of any
/// command, and builds the engine's thread pool, of the size `WIKI_THREADS`
/// names. A public one then judges `WIKI_FREEZE_TIME` before it does
/// anything else: a set value opens stderr with [`PINNED_CLOCK_NOTICE`], and
/// an invalid one is the command's error. A private command's exit code is
/// its caller's protocol, so it never reads the variable, and the merge
/// driver, which runs no parallel stage, never reads `WIKI_THREADS` either.
/// A public command runs to its end past a stderr whose reader has gone,
/// whose lines it drops, as v1 runs one. Where `timings` is given, the
/// engine records the wall time of each stage in it.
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
    interrupt.watch().map_err(CommandError::WatchSignals)?;
    if !matches!(cli.command, Command::Merge(_)) {
        threads::build_pool(config)?;
    }
    let public = cli.command.is_public();
    // A private command's exit code is its caller's protocol, so only a
    // public one runs on past a stderr whose reader has gone.
    output.carry_on(public);
    let mut run = || -> Result<CommandOutcome, CommandError> {
        if public && clock::pinned_now(config)?.is_some() {
            output.notice(PINNED_CLOCK_NOTICE)?;
        }
        let context = match timings {
            Some(timings) => interrupt.context().with_timings(timings),
            None => interrupt.context(),
        };
        cli.command.run(output, config, interrupt, context)
    };
    let result = run();
    output.carry_on(false);
    result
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
    printed
        .and_then(|()| output.flush())
        .map_err(CommandError::Answer)?;
    Ok(CommandOutcome::Success)
}
