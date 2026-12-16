//! The `config` command: the Obsidian config of a wiki installed or brought
//! up to date, and git's merge driver wired again.

use std::path::PathBuf;

use clap::Args;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::merge_driver;
use wiki_core::obsidian;
use wiki_core::root::Inside;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;

use crate::app::init;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::config::Config;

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
    // An empty value is taken, so the command refuses it in v1's words.
    #[arg(
        long,
        value_parser = OsStringValueParser::new().map(PathBuf::from),
        help = "Wiki root directory. Defaults to the enclosing wiki root (the \
            ancestor declaring .wiki/settings.json, else the outermost _index.md \
            chain), else {cwd}/wiki/"
    )]
    path: Option<PathBuf>,
}

/// Runs the `config` command: installs the wiki's Obsidian config and wires
/// git's merge driver, as v1 does.
///
/// The notices print on stderr as the run makes them. The warnings of a
/// setup left unfinished, such as a plugin not downloaded, print on stderr
/// and leave the exit status 0; without any, the run says on stderr that it
/// updated the config, and, on a terminal, names the one manual step. Each
/// attributes file left as it stood for its uncommitted changes is named on
/// stderr last.
pub(crate) fn run(
    output: &mut Output,
    args: &ConfigArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    root::refuse_empty_path(args.path.as_deref())?;
    let resolved = root::resolve(
        output,
        config,
        args.path.as_deref(),
        Inside::Resolve,
        context,
    )?;
    // An attributes file the wiring would read and wait on, or cannot read,
    // or an ignore file its read of an attributes file's changes would, is
    // refused before anything is written.
    merge_driver::refuse_irregular_attributes(&config.git, &resolved.root, context)?;
    merge_driver::refuse_irregular_ignores(&config.git, &resolved.root, context)?;
    let wiring = merge_driver::read_wiring(&config.git, &resolved.root, context)?;
    // The symlinks the run writes through and what the install of the staged
    // config writes are checked first, on one listing of each repository's
    // links, so a vault they would refuse is left as it was.
    let offline = init::offline_mode(config);
    let links = TrackedLinks::new(&config.git, context);
    root::refuse_linked(
        config,
        args.path.as_deref(),
        &resolved.root,
        Writes::Settings,
        &links,
    )?;
    obsidian::check_vault(&resolved.root, offline, &links)?;
    let Run { result, notices } =
        obsidian::update_config(&config.git, &resolved.root, offline, &config.env, context);
    for notice in &notices {
        output.event(notice)?;
    }
    let warnings = result?;
    if warnings.is_empty() {
        output.status("Updated Obsidian config.")?;
        output.terminal_hint(init::OBSIDIAN_SETUP_HINT)?;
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
