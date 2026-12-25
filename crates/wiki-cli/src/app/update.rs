//! The `update` command: the files a plan of the wiki changes, written, or
//! listed under `--check`.

use clap::Args;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::notice::Notice;
use wiki_core::retrieval;
use wiki_core::root::Inside;
use wiki_core::settings::Settings;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;
use wiki_core::update;
use wiki_core::walk::Listing;

use crate::app::condense;
use crate::app::condense::Summary;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Line;
use crate::app::output::Output;
use crate::app::output::plural;
use crate::app::root;
use crate::app::root::RootArgs;
use crate::config::Config;
use crate::interrupt::Interrupt;

/// The arguments of `update`.
#[derive(Debug, Args)]
#[command(
    about = "Update wiki files",
    long_about = "Update wiki files\n\n\
        Rewrites whatever drifted from the generated form: index links, frontmatter \
        fields, and CRLF line endings. Restores a missing .wiki/settings.json ({}) and \
        prunes broken links, announcing each removal. Narrations condense to one count \
        line per category by default, a lone skip keeping its own line, which names \
        the file; --full prints every line. Exits 0 after a successful run; with \
        --check, writes nothing and exits 1 when changes are pending, and a command \
        error exits 2 -- so a gate reading --check's 1 as pending drift never reads a \
        failed run as one. A missing .wiki/settings.json that git still holds is not \
        restored: the command stops and says to restore it from git.\n\n\
        Use --rebuild-retrieval or --snapshot to rebuild the index for the \
        whole wiki without changing wiki files."
)]
pub(crate) struct UpdateArgs {
    #[arg(help = "Restrict scope to named subtree (relative path)")]
    name: Option<String>,
    #[command(flatten)]
    root: RootArgs,
    #[arg(long, help = "Report files that would change without writing them")]
    check: bool,
    #[arg(
        long,
        help = "Print every narration line instead of per-category counts"
    )]
    full: bool,
    #[arg(
        long,
        help = "Print one line per narration category: its count, or a lone skip \
            (the default)"
    )]
    count: bool,
    #[arg(
        long,
        conflicts_with_all = ["name", "check", "full", "count"],
        help = "Rebuild the retrieval index instead of updating wiki files"
    )]
    rebuild_retrieval: bool,
    #[arg(
        long,
        conflicts_with_all = ["name", "check", "full", "count"],
        help = "Rebuild the retrieval index, save an immutable snapshot and print its ID"
    )]
    snapshot: bool,
}

/// Validates the options before root discovery. Diagnostics precede both
/// the list of pending changes and any error after a partial write.
pub(crate) fn run(
    output: &mut Output,
    args: &UpdateArgs,
    config: &Config,
    interrupt: &Interrupt,
    context: Context<'_>,
    pinned: Option<i64>,
) -> Result<CommandOutcome, CommandError> {
    let path = args.root.checked_path()?;
    if args.full && args.count {
        return Err(CommandError::ExclusiveOptions {
            first: "--full",
            second: "--count",
        });
    }
    let resolved = root::resolve(output, config, path, Inside::Resolve, context)?;
    // A write goes through no symlink git tracks; a check writes nothing.
    if !args.check {
        let links = TrackedLinks::new(&config.git, context);
        let writes = if args.snapshot {
            Writes::PublishSnapshot
        } else if args.rebuild_retrieval {
            Writes::Retrieval
        } else {
            Writes::Cache
        };
        resolved.refuse_linked(writes, &links)?;
    }
    let settings = config.settings(resolved.root);
    let mut listing = Listing::from_settings(&settings, &config.git);
    if args.rebuild_retrieval || args.snapshot {
        return rebuild(output, &mut listing, &settings, args.snapshot, context);
    }
    let name = args.name.as_deref().unwrap_or_default();
    let Run {
        result,
        mut notices,
    } = if args.check {
        update::check(&mut listing, &settings, name, pinned, context)
    } else {
        update::write(&mut listing, &settings, name, pinned, context)
    };
    let stopped = !args.check && matches!(result, Err(update::UpdateError::Interrupted(_)));
    condense::print(output, interrupt, || {
        let notices = condense::reported(&mut notices, stopped);
        match (args.full, args.check) {
            (false, false) => condense::grouped(notices, Summary::Update),
            (false, true) => condense::grouped(notices, Summary::Check),
            (true, false) => notices.iter().map(Line::notice).collect(),
            (true, true) => notices
                .iter()
                .map(|notice| Line::of(notice, condense::check_line(notice)))
                .collect(),
        }
    })?;
    let files = result?;
    let count = files.len();
    let suffix = plural(count);
    if files.is_empty()
        && !notices
            .iter()
            .any(|notice| matches!(notice, Notice::WriteSkip { .. }))
    {
        output.status("Nothing to update.")?;
        return Ok(CommandOutcome::Success);
    }
    if !args.check {
        output.status(&format!("Updated {count} file{suffix}."))?;
        return Ok(CommandOutcome::Success);
    }
    for path in &files {
        output.data(&format!("Would update: {path}"))?;
    }
    output.status(&format!(
        "\n{count} file{suffix} would change (run without --check to apply)."
    ))?;
    Ok(CommandOutcome::Negative)
}

/// Rebuild both the literal and stemmed indexes without touching wiki files.
fn rebuild(
    output: &mut Output,
    listing: &mut Listing<'_>,
    settings: &Settings,
    snapshot: bool,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    let run = retrieval::rebuild_retrieval(listing, settings, true, snapshot, context);
    output.warnings(&run.notices)?;
    let stats = run.result?;
    if let Some(snapshot_id) = &stats.snapshot_id {
        output.data(snapshot_id)?;
    }
    output.status(&format!(
        "Rebuilt retrieval index: {} pages, {} chunks, {} entities, {} edges.",
        stats.pages, stats.chunks, stats.entities, stats.edges
    ))?;
    Ok(CommandOutcome::Success)
}
