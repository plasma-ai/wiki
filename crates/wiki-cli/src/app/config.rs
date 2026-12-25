//! The `config` command and the Git and Obsidian setup shared with `init`.

use std::ffi::OsStr;
use std::path::Path;

use clap::Args;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::git::Git;
use wiki_core::merge_driver;
use wiki_core::merge_driver::MergeDriverError;
use wiki_core::merge_driver::Wiring;
use wiki_core::obsidian;
use wiki_core::root::Inside;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::app::root::RootArgs;
use crate::config::Config;

pub(super) const OBSIDIAN_HINT: &str = "In Obsidian: Settings -> Community plugins -> \
    turn off Restricted Mode, then enable Front Matter Title and Wiki Root Links if needed.";

/// The arguments of `config`.
#[derive(Debug, Args)]
#[command(
    about = "Install or refresh the Obsidian integration config",
    long_about = "Install or refresh the Obsidian integration config\n\n\
        Copies .wiki/obsidian/ into .obsidian/ (downloading pinned plugin code), copies \
        the bundled Wiki Root Links plugin from the package and enables it, seeds \
        Obsidian's new-link format (newLinkFormat: absolute in .obsidian/app.json) when \
        the vault has none (a value you have chosen stands), restores a missing \
        .wiki/settings.json ({}), registers the git merge driver in the repo's local \
        config, and maps it in .gitattributes -- **/_index.md at the repo root, *.md in \
        the wiki root -- skipping a file with pending edits (you commit both yourself). \
        Run once per clone. Exits 0 even when a plugin download fails -- download \
        failures are stderr warnings (re-run online to finish setup), never the exit \
        code. A missing .wiki/settings.json that git still holds is not restored: the \
        command stops and says to restore it from git."
)]
pub(crate) struct ConfigArgs {
    #[command(flatten)]
    root: RootArgs,
}

/// Refreshes the vault and reports its status before registering Git's merge driver.
pub(crate) fn run(
    output: &mut Output,
    args: &ConfigArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    let path = args.root.checked_path()?;
    let resolved = root::resolve(output, config, path, Inside::Resolve, context)?;
    let wiring = prepare_wiring(&config.git, &resolved.root, context)?;
    let offline = offline_mode(config);
    let links = TrackedLinks::new(&config.git, context);
    resolved.refuse_linked(Writes::Settings, &links)?;
    obsidian::check_vault(&resolved.root, offline, &links)?;

    let warnings = update_vault(output, config, &resolved.root, offline, context)?;
    if warnings.is_empty() {
        output.status("Updated Obsidian config.")?;
        output.terminal_hint(OBSIDIAN_HINT)?;
    } else {
        for warning in &warnings {
            output.warning(warning)?;
        }
    }
    let skipped = merge_driver::write_wiring(&config.git, wiring.as_ref(), context)?;
    for line in &skipped {
        output.warning(line)?;
    }
    Ok(CommandOutcome::Success)
}

/// Checks Git's inputs before either command writes a file. A FIFO in the
/// attributes or ignore files could block Git while it checks for local edits.
pub(super) fn prepare_wiring(
    git: &Git,
    root: &Path,
    context: Context<'_>,
) -> Result<Option<Wiring>, MergeDriverError> {
    merge_driver::refuse_irregular_attributes(git, root, context)?;
    merge_driver::refuse_irregular_ignores(git, root, context)?;
    merge_driver::read_wiring(git, root, context)
}

pub(super) fn offline_mode(config: &Config) -> Option<&OsStr> {
    config
        .env
        .iter()
        .find(|(name, _)| name == obsidian::OFFLINE_MODE)
        .map(|(_, value)| value.as_os_str())
}

/// Reports vault notices even on failure. Each command prints the remaining
/// setup warnings at a different point relative to the Git changes.
pub(super) fn update_vault(
    output: &mut Output,
    config: &Config,
    root: &Path,
    offline: Option<&OsStr>,
    context: Context<'_>,
) -> Result<Vec<String>, CommandError> {
    let Run { result, notices } =
        obsidian::update_config(&config.git, root, offline, &config.env, context);
    for notice in &notices {
        output.event(notice)?;
    }
    result.map_err(CommandError::from)
}
