//! wiki's own command line: its arguments, its writer, what a command
//! returns, and one module per command.
//!
//! It prints what v1 prints, in v1's forms, so every byte of a run can be
//! compared with v1's: the product and the narration on stdout, the notices
//! and v1's other stderr text on stderr, and a failure as `Error:` and v1's
//! message.

use clap::Parser as _;
use clap::error::ErrorKind;

use crate::app::args::Cli;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::config::Config;

mod args;
mod install;
pub(crate) mod outcome;
pub(crate) mod output;
mod probe;

/// Parses the command line and runs the command it names.
///
/// What the parser answers itself, help, the version or a usage error, it
/// prints as v1's parser does.
pub(crate) fn run(output: &mut Output, config: &Config) -> Result<CommandOutcome, CommandError> {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return answer(output, error),
    };
    cli.command.run(output, config)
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
