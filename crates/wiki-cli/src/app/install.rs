//! The `install` command.

use std::path::Path;

use clap::Args;
use wiki_core::skill;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::config::Config;

/// The arguments of `install`.
#[derive(Debug, Args)]
#[command(
    about = "Install the wiki skill for Claude Code and Codex.",
    long_about = "Install the wiki skill for Claude Code and Codex.\n\n\
        Copies the bundled skill into the Claude (.claude/skills) and Codex \
        (.agents/skills) skill directories. Targets your home directory by \
        default, or the current project with --project. --link symlinks the \
        skill instead of copying it, for an editable install, where source \
        edits apply without re-installing."
)]
pub(crate) struct InstallArgs {
    #[arg(long, help = "Install the skill in cwd rather than home directory.")]
    project: bool,
    #[arg(
        long,
        help = "Symlink the bundled skill instead of copying (requires the package \
            files on disk, e.g. an editable install), so source edits apply without \
            re-installing."
    )]
    link: bool,
}

/// Runs the `install` command: copies or links each bundled skill into the
/// skills directory of each agent, and names each one it placed, as v1 does.
pub(crate) fn run(
    output: &mut Output,
    args: &InstallArgs,
    config: &Config,
) -> Result<CommandOutcome, CommandError> {
    let root = if args.project {
        Path::new(".")
    } else {
        config
            .home
            .as_deref()
            .ok_or(CommandError::NoHomeDirectory)?
    };
    let (skills, verb) = if args.link {
        (skill::link(Path::new(skill::SOURCE_DIR), root)?, "Linked")
    } else {
        (skill::install(root)?, "Installed")
    };
    for skill in skills {
        let path = skill.path.display();
        output.status(&format!("{verb} {} -> {path}.", skill.name))?;
    }
    Ok(CommandOutcome::Success)
}
