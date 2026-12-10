//! The hidden `_merge` command, the git merge driver.

use std::env;
use std::ffi::OsString;
use std::path::Path;

use clap::Args;
use wiki_core::Context;
use wiki_core::merge;
use wiki_core::merge::MergeEnvironment;
use wiki_core::merge::MergeFiles;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::config::Config;

/// Run the wiki merge driver (invoked by git).
///
/// init/config register a merge.wiki driver that runs `wiki _merge %O %A %B
/// %L %P`, which falls back to git's own text merge when the CLI is not on
/// PATH. The real pathname (%P) dispatches internally, so the registration
/// string never changes: an `_index.md` below a declared wiki root gets the
/// field-aware index merge, a page the wiki manages a text merge over
/// settled stamps, and everything else a plain text merge.
// A %P pathname may open with a dash, so the parser reads every argument as
// a value (`args::merge_values`), a help flag included: a pathname such as
// `-h` read as one would exit 0 with nothing merged, which git takes for a
// clean merge.
#[derive(Debug, Args)]
pub(crate) struct MergeArgs {
    #[arg(help = "Common ancestor version (%O).")]
    base: OsString,
    #[arg(help = "Current branch version (%A); receives the merged result.")]
    ours: OsString,
    #[arg(help = "Other branch version (%B).")]
    theirs: OsString,
    #[arg(help = "Conflict-marker size (%L).")]
    marker_size: OsString,
    #[arg(help = "Repo-relative pathname of the merging file (%P).")]
    pathname: OsString,
}

/// Runs the `_merge` command: merges the three files git hands it, passes on
/// what the merge wrote, and exits with the merge's code, as v1 does.
pub(crate) fn run(
    output: &mut Output,
    args: &MergeArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    let env: Vec<(OsString, OsString)> = env::vars_os().collect();
    let files = MergeFiles {
        base: Path::new(&args.base),
        ours: Path::new(&args.ours),
        theirs: Path::new(&args.theirs),
        marker_size: &args.marker_size,
        pathname: &args.pathname,
    };
    let environment = MergeEnvironment {
        env: &env,
        git: &config.git,
        tzpath: &config.tzpath,
        cwd: config.cwd.as_deref().ok(),
    };
    let merged = merge::merge(files, environment, context)?;
    // git reads the exit code as the merge's outcome, so a reader that
    // closed stdout or stderr never makes a failed merge a clean one.
    match output.passthrough(&merged.stdout, &merged.stderr) {
        Err(error) if error.is_closed_pipe() => {}
        written => written?,
    }
    Ok(CommandOutcome::Exit(merged.code))
}
