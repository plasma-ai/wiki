//! The `install` command.

use std::path::Path;

use clap::Args;
use wiki_core::Context;
use wiki_core::root::ResolveRootError;
use wiki_core::skill;
use wiki_core::skill::Destinations;
use wiki_core::skill::InstallSkillsError;
use wiki_core::skill::InstalledSkill;
use wiki_core::tracked::TrackedLinks;
use wiki_pytext::codec;
use wiki_pytext::path;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::config::Config;

/// The arguments of `install`.
#[derive(Debug, Args)]
#[command(
    about = "Install the wiki skill for Claude Code and Codex",
    long_about = "Install the wiki skill for Claude Code and Codex\n\n\
        Copies the bundled skill into the Claude (.claude/skills) and Codex \
        (.agents/skills) skill directories. Targets your home directory by \
        default, or the current project with --project. Replaces each existing \
        wiki skill, including a symbolic link. Use --link for an editable \
        install from a development checkout."
)]
pub(crate) struct InstallArgs {
    #[arg(long, help = "Install the skill in cwd rather than home directory")]
    project: bool,
    // A binary built in an installer's cache checkout links into that cache.
    #[arg(
        long,
        help = "Link the skill from the git checkout that built the binary so \
            source edits take effect immediately. Published wheels and source \
            archives have no checkout. A binary installed from a git URL (uv tool install \
            git+<url>, cargo install --git <url>) links into the checkout in the \
            installer's cache, which a cache clean removes, so use one built in a \
            development clone"
    )]
    link: bool,
}

/// Runs the `install` command: copies or links each bundled skill into the
/// skills directory of each agent, and names each one on stderr as it is
/// placed, as v1 does, so a failed line stops the command before the next
/// one.
///
/// A project's agent folders came with its repository, so with `--project`
/// a symlink git tracks there, or on the working folder as the shell reached
/// it, is refused before any write ([`Destinations::project`]); a
/// home's, which a dotfiles repository may track, are the user's own, and no
/// link there is checked.
pub(crate) fn run(
    output: &mut Output,
    args: &InstallArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    // The root is absolute, as v1's `Path.cwd()` gives it and its
    // `Path.resolve` reads a relative home from the working folder.
    let cwd = || {
        config.cwd.as_deref().map_err(|error| {
            CommandError::ResolveRoot(ResolveRootError::Cwd {
                text: codec::os_error_text(error),
            })
        })
    };
    let destinations = if args.project {
        let links = TrackedLinks::new(&config.git, context);
        Destinations::project(&links, cwd()?, config.pwd.as_deref())?
    } else {
        let home = home(config.user_home.as_deref())?;
        let root = if home.is_absolute() {
            home.to_path_buf()
        } else {
            cwd()?.join(home)
        };
        Destinations::home(&root).map_err(InstallSkillsError::PrepareDirectory)?
    };
    let mut placed = |verb: &str, skill: InstalledSkill| -> Result<(), CommandError> {
        let name = path::diagnostic(&skill.name);
        let path = path::diagnostic(&skill.path);
        output.status(&format!("{verb} {name} -> {path}."))?;
        if let Some(warning) = skill.warning {
            output.warning(&warning)?;
        }
        Ok(())
    };
    if args.link {
        skill::link(Path::new(skill::CHECKOUT_DIR), &destinations, |skill| {
            placed("Linked", skill)
        })?;
    } else {
        skill::install(&destinations, |skill| placed("Installed", skill))?;
    }
    Ok(CommandOutcome::Success)
}

/// Refuses an empty home before it can turn into a write at the filesystem root.
fn home(user_home: Option<&Path>) -> Result<&Path, CommandError> {
    user_home
        .filter(|home| !home.as_os_str().is_empty() && *home != Path::new("~"))
        .ok_or(CommandError::NoHomeDirectory)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that a missing user database entry cannot select an install directory.
    #[test]
    fn install_requires_a_home_when_home_is_unset() {
        assert!(matches!(home(None), Err(CommandError::NoHomeDirectory)));
    }
}
