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

/// Runs the `completion` command.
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
    output.data_text(&script)?;
    Ok(CommandOutcome::Success)
}

/// Returns the command tree a script completes: `command` without the
/// subcommands it hides from its help, at any depth.
///
/// `clap_complete` writes every subcommand it is handed, hidden or not, and
/// clap has no call that takes one out of a tree. So a tree that hides a
/// subcommand is copied without it. The copy is made from a built tree,
/// because building is what applies a command's settings: it adds the help
/// and version flags, hands global options and a propagated version down, and
/// chooses the wording of the help flag. A tree that hides nothing is kept
/// whole.
fn shown(command: &clap::Command) -> clap::Command {
    if !hides_a_subcommand(command) {
        return command.clone();
    }
    let mut built = command.clone();
    built.build();
    copy_shown(&built)
}

/// Returns a copy of the built command `built` that holds what a script
/// reads of it, without its hidden subcommands.
///
/// The copy keeps the help and version flags as the arguments they were
/// built into, so it turns off the ones clap would add when the script is
/// written. It leaves out the `help` subcommand clap built and lets clap
/// build it again from the subcommands that show: clap keeps global options
/// out of a `help` subcommand only when it builds that subcommand itself. The
/// copy also carries the settings clap checks an argument layout against,
/// because clap checks the copy when it builds it.
fn copy_shown(built: &clap::Command) -> clap::Command {
    let builds_help = !built.is_disable_help_subcommand_set();
    let mut copy = clap::Command::new(built.get_name().to_owned())
        .visible_aliases(built.get_visible_aliases().map(str::to_owned))
        .args(built.get_arguments().cloned())
        .groups(built.get_groups().cloned())
        .subcommands(
            built
                .get_subcommands()
                .filter(|subcommand| !subcommand.is_hide_set())
                .filter(|subcommand| !(builds_help && subcommand.get_name() == "help"))
                .map(copy_shown),
        )
        .disable_help_flag(true)
        .disable_version_flag(true)
        .disable_help_subcommand(!builds_help)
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

/// Returns whether `command` hides a subcommand at any depth.
fn hides_a_subcommand(command: &clap::Command) -> bool {
    command
        .get_subcommands()
        .any(|subcommand| subcommand.is_hide_set() || hides_a_subcommand(subcommand))
}
