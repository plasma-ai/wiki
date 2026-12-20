//! The `install` command.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use clap::Args;
use wiki_core::Context;
use wiki_core::root::ResolveRootError;
use wiki_core::skill;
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
        default, or the current project with --project. --link symlinks the \
        skill instead of copying it, for an editable install, where source \
        edits apply without re-installing."
)]
pub(crate) struct InstallArgs {
    #[arg(long, help = "Install the skill in cwd rather than home directory")]
    project: bool,
    // NOTE: The help is v1's sentence with one of the binary's own after it:
    // a binary built in an installer's cache checkout links into that cache.
    #[arg(
        long,
        help = "Symlink the bundled skill instead of copying (requires the package \
            files on disk, e.g. an editable install), so source edits apply without \
            re-installing. A binary installed from a git URL (uv tool install \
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
/// it, is refused before any write ([`skill::refuse_project_links`]); a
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
    let root: PathBuf = if args.project {
        let root = cwd()?.to_path_buf();
        let links = TrackedLinks::new(&config.git, context);
        skill::refuse_project_links(&links, &root, config.pwd.as_deref())?;
        root
    } else {
        let home = home(config.user_home.as_deref())?;
        if home.is_absolute() {
            home.to_path_buf()
        } else {
            cwd()?.join(home)
        }
    };
    let mut placed = |verb: &str, skill: InstalledSkill| -> Result<(), CommandError> {
        let name = path::diagnostic(&skill.name);
        let path = path::diagnostic(&skill.path);
        output.status(&format!("{verb} {name} -> {path}."))?;
        Ok(())
    };
    if args.link {
        skill::link(Path::new(skill::CHECKOUT_DIR), &root, |skill| {
            placed("Linked", skill)
        })?;
    } else {
        skill::install(&root, |skill| placed("Installed", skill))?;
    }
    Ok(CommandOutcome::Success)
}

/// Returns the home directory `install` writes under, as `pathlib`'s
/// `Path.home()` gives it from `user_home`: its trailing separators are
/// dropped, an empty one is `/`, and one of `~` alone is no home.
fn home(user_home: Option<&Path>) -> Result<&Path, CommandError> {
    let bytes = user_home
        .ok_or(CommandError::NoHomeDirectory)?
        .as_os_str()
        .as_bytes();
    let end = bytes
        .iter()
        .rposition(|&byte| byte != b'/')
        .map_or(0, |last| last + 1);
    match &bytes[..end] {
        b"" => Ok(Path::new("/")),
        b"~" => Err(CommandError::NoHomeDirectory),
        home => Ok(Path::new(OsStr::from_bytes(home))),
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
    #[test_case(Some("/Users/ada//"), Some("/Users/ada") ; "a home with trailing separators")]
    #[test_case(Some("//"), Some("/") ; "a home of separators alone")]
    #[test_case(Some("~"), None ; "a tilde")]
    #[test_case(Some("~/"), None ; "a tilde with a trailing separator")]
    #[test_case(Some("~ada"), Some("~ada") ; "a home that opens with a tilde")]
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
