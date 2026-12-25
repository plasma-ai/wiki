//! The `completion` command.

use clap::Args;
use clap::CommandFactory as _;
use clap_complete::Shell;

use crate::app::args::Cli;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;

/// The arguments of `completion`.
#[derive(Debug, Args)]
#[command(
    about = "Print a shell completion script",
    long_about = "Print a shell completion script\n\n\
        Writes the script for SHELL to stdout. It completes the public commands \
        and their options; load it from the shell's startup file, as \
        `eval \"$(wiki completion bash)\"` does in ~/.bashrc."
)]
pub(crate) struct CompletionArgs {
    #[arg(help = "Shell to write the script for")]
    shell: Shell,
}

/// Generates a shell script for the public commands and their options.
pub(crate) fn run(
    output: &mut Output,
    args: &CompletionArgs,
) -> Result<CommandOutcome, CommandError> {
    // Build first so every command inherits its global options and flags.
    let mut cli = Cli::command();
    cli.build();
    let mut command = public_commands(&cli);
    let name = command.get_name().to_owned();
    // `generate` panics on write errors. Buffer the script for a checked write.
    let mut script = Vec::new();
    clap_complete::generate(args.shell, &mut command, name, &mut script);
    let script = String::from_utf8(script).expect("clap_complete should write UTF-8 text");
    output.data_text(&script)?;
    Ok(CommandOutcome::Success)
}

/// Copies the built tree without hidden commands, which `clap_complete`
/// would otherwise include in the script.
///
/// Clap cannot remove subcommands in place. Let it regenerate the `help`
/// subtree so it omits global options and hidden commands.
/// Help and version flags are already present in the copied arguments.
fn public_commands(built: &clap::Command) -> clap::Command {
    let disable_help = built.is_disable_help_subcommand_set();
    let subcommands = built
        .get_subcommands()
        .filter(|command| !command.is_hide_set())
        .filter(|command| disable_help || command.get_name() != "help")
        .map(public_commands);
    let mut copy = clap::Command::new(built.get_name().to_owned())
        .visible_aliases(built.get_visible_aliases().map(str::to_owned))
        .args(built.get_arguments().cloned())
        .groups(built.get_groups().cloned())
        .subcommands(subcommands)
        .disable_help_flag(true)
        .disable_version_flag(true)
        .disable_help_subcommand(disable_help)
        .allow_external_subcommands(built.is_allow_external_subcommands_set())
        .allow_missing_positional(built.is_allow_missing_positional_set())
        .subcommand_negates_reqs(built.is_subcommand_negates_reqs_set());
    if let Some(about) = built.get_about() {
        copy = copy.about(about.clone());
    }
    if let Some(version) = built.get_version() {
        copy = copy.version(version.to_owned());
    }
    if let Some(long_version) = built.get_long_version() {
        copy = copy.long_version(long_version.to_owned());
    }
    copy
}
