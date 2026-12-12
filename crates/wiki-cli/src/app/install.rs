//! The `install` command.

use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use clap::Args;
use wiki_core::skill;
use wiki_core::skill::InstalledSkill;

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
        default, or the current project with --project. --link symlinks the \
        skill instead of copying it, for an editable install, where source \
        edits apply without re-installing."
)]
pub(crate) struct InstallArgs {
    #[arg(long, help = "Install the skill in cwd rather than home directory")]
    project: bool,
    #[arg(
        long,
        help = "Symlink the bundled skill instead of copying (requires the package \
            files on disk, e.g. an editable install), so source edits apply without \
            re-installing"
    )]
    link: bool,
}

/// Runs the `install` command: copies or links each bundled skill into the
/// skills directory of each agent, and names each one on stderr as it is
/// placed, as v1 does, so a failed line stops the command before the next
/// one.
pub(crate) fn run(
    output: &mut Output,
    args: &InstallArgs,
    config: &Config,
) -> Result<CommandOutcome, CommandError> {
    let root = if args.project {
        Path::new(".")
    } else {
        home(config.user_home.as_deref())?
    };
    let mut placed = |verb: &str, skill: InstalledSkill| -> Result<(), CommandError> {
        let path = skill.path.display();
        output.status(&format!("{verb} {} -> {path}.", skill.name))?;
        Ok(())
    };
    if args.link {
        skill::link(Path::new(skill::SOURCE_DIR), root, |skill| {
            placed("Linked", skill)
        })?;
    } else {
        skill::install(root, |skill| placed("Installed", skill))?;
    }
    Ok(CommandOutcome::Success)
}

/// Returns the home directory `install` writes under, as `pathlib`'s
/// `Path.home()` gives it from `user_home`: an empty one is `/`, and one
/// that opens with `~` is no home.
fn home(user_home: Option<&Path>) -> Result<&Path, CommandError> {
    match user_home {
        Some(home) if home.as_os_str().is_empty() => Ok(Path::new("/")),
        Some(home) if !home.as_os_str().as_bytes().starts_with(b"~") => Ok(home),
        _ => Err(CommandError::NoHomeDirectory),
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;

    /// Checks that the home `install` writes under is read as `pathlib`
    /// reads it, and that where it finds none the command fails.
    #[test_case(Some("/Users/ada"), Some("/Users/ada") ; "a home")]
    #[test_case(Some(""), Some("/") ; "an empty home")]
    #[test_case(Some("~ada"), None ; "a home that opens with a tilde")]
    #[test_case(None, None ; "no home")]
    fn the_home_is_read_as_pathlib_reads_it(user_home: Option<&str>, root: Option<&str>) {
        let found = home(user_home.map(Path::new));
        match root {
            Some(root) => assert_eq!(found.ok(), Some(Path::new(root))),
            None => assert!(
                matches!(found, Err(CommandError::NoHomeDirectory)),
                "{found:?}"
            ),
        }
    }
}
