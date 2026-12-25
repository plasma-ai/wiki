//! The `install` command.

use std::path::Path;
use std::path::PathBuf;

use clap::Args;
use wiki_core::Context;
use wiki_core::skill;
use wiki_core::skill::Destinations;
use wiki_core::skill::InstallSkillsError;
use wiki_core::skill::InstalledSkill;
use wiki_core::tracked::TrackedLinks;
use wiki_pytext::path;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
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

/// Copies or links each skill and reports it before installing the next.
///
/// A project checkout can supply links along the shell's path or in either
/// agent's folder. Home installs trust the user's own dotfile links.
pub(crate) fn run(
    output: &mut Output,
    args: &InstallArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    let destinations = if args.project {
        let links = TrackedLinks::new(&config.git, context);
        Destinations::project(&links, root::cwd(config)?, config.pwd.as_deref())?
    } else {
        Destinations::home(&home(config)?).map_err(InstallSkillsError::PrepareDirectory)?
    };

    let mut report = |verb: &str, skill: InstalledSkill| -> Result<(), CommandError> {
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
            report("Linked", skill)
        })?;
    } else {
        skill::install(&destinations, |skill| report("Installed", skill))?;
    }
    Ok(CommandOutcome::Success)
}

/// Resolves a relative home from the working directory. An empty home
/// must never turn into a write at the filesystem root.
fn home(config: &Config) -> Result<PathBuf, CommandError> {
    let home = config
        .user_home
        .as_deref()
        .filter(|home| !home.as_os_str().is_empty() && *home != Path::new("~"))
        .ok_or(CommandError::NoHomeDirectory)?;
    if home.is_absolute() {
        Ok(home.to_path_buf())
    } else {
        Ok(root::cwd(config)?.join(home))
    }
}
