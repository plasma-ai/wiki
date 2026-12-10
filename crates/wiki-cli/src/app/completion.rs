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

#[cfg(test)]
mod tests {
    use clap::Arg;
    use clap::ArgAction;
    use clap::ArgGroup;
    use clap::ValueEnum as _;

    use super::*;

    /// Builds a command tree with its hidden subcommands, or without them.
    type Shape = fn(bool) -> clap::Command;

    /// Checks that a tool with hidden commands gets the script it would get
    /// if those commands did not exist, for each shape of tree below.
    #[test]
    fn script_is_the_one_of_the_tool_without_its_hidden_commands() {
        let shapes: [(&str, Shape); 9] = [
            ("hidden at the root and in a group", nested),
            ("hidden in a group only", group_only),
            ("version handed down, no help command", root_settings),
            ("option that conflicts with a group", group_conflict),
            ("long help and an alias", long_help),
            ("only a long version", long_version),
            ("subcommands of other programs", external),
            ("optional argument before a required", missing_positional),
            ("required last argument beside a subcommand", last_argument),
        ];
        for (name, shape) in shapes {
            for shell in Shell::value_variants() {
                let got = script(*shell, shown(&shape(true)));
                let want = script(*shell, shape(false));
                assert_eq!(got, want, "{name}, {shell}");
            }
        }
    }

    /// Renders the completion script of `command` for `shell`.
    fn script(shell: Shell, mut command: clap::Command) -> String {
        let mut script = Vec::new();
        clap_complete::generate(shell, &mut command, "tool", &mut script);
        String::from_utf8(script).expect("the script should be UTF-8 text")
    }

    /// Returns `command` with the subcommand `_private`, hidden, when
    /// `hides` is set, and unchanged otherwise.
    fn private(command: clap::Command, hides: bool) -> clap::Command {
        if hides {
            command.subcommand(clap::Command::new("_private").hide(true))
        } else {
            command
        }
    }

    /// Returns a group named `cache` that holds one visible subcommand.
    fn cache() -> clap::Command {
        clap::Command::new("cache")
            .about("Manage the cache")
            .subcommand(clap::Command::new("list").about("List the cache"))
    }

    /// Returns a root with a version, a global option and one visible
    /// subcommand.
    fn root() -> clap::Command {
        clap::Command::new("tool")
            .version("1.2.3")
            .arg(
                Arg::new("verbose")
                    .long("verbose")
                    .global(true)
                    .action(ArgAction::SetTrue),
            )
            .subcommand(clap::Command::new("open").about("Open a file"))
    }

    /// Returns a root and a group that each hide a subcommand.
    fn nested(hides: bool) -> clap::Command {
        private(root().subcommand(private(cache(), hides)), hides)
    }

    /// Returns a root that hides nothing over a group that hides a subcommand.
    fn group_only(hides: bool) -> clap::Command {
        root().subcommand(private(cache(), hides))
    }

    /// Returns a root that hands its version down and has no `help` subcommand.
    fn root_settings(hides: bool) -> clap::Command {
        nested(hides)
            .propagate_version(true)
            .disable_help_subcommand(true)
    }

    /// Returns a root with an option that conflicts with a group of options.
    fn group_conflict(hides: bool) -> clap::Command {
        let command = root()
            .arg(Arg::new("json").long("json").action(ArgAction::SetTrue))
            .arg(Arg::new("yaml").long("yaml").action(ArgAction::SetTrue))
            .group(ArgGroup::new("format").args(["json", "yaml"]))
            .arg(
                Arg::new("raw")
                    .long("raw")
                    .action(ArgAction::SetTrue)
                    .conflicts_with("format"),
            );
        private(command, hides)
    }

    /// Returns a root over a group that has long help and a visible alias.
    fn long_help(hides: bool) -> clap::Command {
        let cache = cache()
            .long_about("Manage the cache.\n\nEntries are kept for a day.")
            .visible_alias("c");
        root().subcommand(private(cache, hides))
    }

    /// Returns a root that has only a long version.
    fn long_version(hides: bool) -> clap::Command {
        let command = clap::Command::new("tool")
            .long_version("1.2.3 (2026-01-01)")
            .subcommand(clap::Command::new("open"));
        private(command, hides)
    }

    /// Returns a root over a command that takes the subcommands of other
    /// programs.
    fn external(hides: bool) -> clap::Command {
        let run = clap::Command::new("run").allow_external_subcommands(true);
        root().subcommand(private(run, hides))
    }

    /// Returns a root over a command with an optional argument before a
    /// required one.
    fn missing_positional(hides: bool) -> clap::Command {
        let copy = clap::Command::new("copy")
            .allow_missing_positional(true)
            .arg(Arg::new("source"))
            .arg(Arg::new("target").required(true));
        private(root().subcommand(copy), hides)
    }

    /// Returns a root over a command with a required last argument beside a
    /// subcommand.
    fn last_argument(hides: bool) -> clap::Command {
        let exec = clap::Command::new("exec")
            .subcommand_negates_reqs(true)
            .arg(Arg::new("command").last(true).required(true).num_args(1..))
            .subcommand(clap::Command::new("list"));
        private(root().subcommand(exec), hides)
    }
}
