//! The `completion` command.

use clap::Args;
use clap::Command;
use clap::CommandFactory as _;
use clap_complete::Shell;

use crate::cli::Cli;
use crate::command::CommandError;
use crate::command::CommandOutcome;
use crate::output::Output;

/// Print a shell completion script
#[derive(Debug, Args)]
pub(crate) struct CompletionArgs {
    /// Shell to write the script for
    shell: Shell,
}

/// Runs the `completion` command.
#[expect(
    clippy::disallowed_methods,
    reason = "the script is clap's own text, which ends its lines with a line feed"
)]
pub(crate) fn run(
    output: &mut Output,
    args: &CompletionArgs,
) -> Result<CommandOutcome, CommandError> {
    // `generate` panics when its writer fails, so it writes to memory and the
    // output type makes the checked write.
    let mut command = shown(&Cli::command());
    let name = command.get_name().to_owned();
    let mut script = Vec::new();
    clap_complete::generate(args.shell, &mut command, name, &mut script);
    let script = String::from_utf8(script).expect("clap_complete should write UTF-8 text");
    for line in script.lines() {
        output.data(line)?;
    }
    Ok(CommandOutcome::Success)
}

/// Returns the command tree a script completes: `root` without the
/// subcommands it hides from its help.
///
/// `clap_complete` writes every subcommand it is handed, hidden or not, and
/// clap has no call that takes one out of a tree. So the tree is built again
/// from what a script reads of the root: its name, its version, its about
/// line, its arguments, and the subcommands that show.
fn shown(root: &Command) -> Command {
    let mut command = Command::new(root.get_name().to_owned())
        .args(root.get_arguments().cloned())
        .subcommands(
            root.get_subcommands()
                .filter(|subcommand| !subcommand.is_hide_set())
                .cloned(),
        );
    if let Some(version) = root.get_version() {
        command = command.version(version.to_owned());
    }
    if let Some(about) = root.get_about() {
        command = command.about(about.clone());
    }
    command
}
