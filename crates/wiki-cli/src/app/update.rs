//! The `update` command: the files a plan of the wiki changes, written, or
//! listed under `--check`.

use std::ffi::c_int;

use clap::Args;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::notice::Level;
use wiki_core::notice::Notice;
use wiki_core::retrieval;
use wiki_core::root::Inside;
use wiki_core::settings::Settings;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;
use wiki_core::update;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::app::clock;
use crate::app::condense;
use crate::app::condense::Said;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Line;
use crate::app::output::Output;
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
    // The name is taken as UTF-8, as the resolution reads it, so a name
    // that is not is a usage error where v1 resolves it.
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

/// Runs the `update` command: writes the files a plan of the wiki changes
/// and says how many it wrote, or, under `--check`, prints each file a
/// write would change and exits 1, or says nothing would change, as v1 does.
///
/// The options are checked in v1's order, before the wiki is found: an
/// empty `--path`, then `--full` given with `--count`. The run's notices
/// print on stderr before the count or the files: each as its description
/// says it under `--full`, worded as pending in a check, and otherwise
/// condensed, as v1 condenses them, worded for a write or for a check. A
/// failure follows them, so the notices of a write that fails after some
/// files are written, such as that of a restored settings file, are still
/// said. Once a signal has arrived it prints no answer, and a write the
/// signal stopped says none of the plan's changes ([`said`]).
pub(crate) fn run(
    output: &mut Output,
    args: &UpdateArgs,
    config: &Config,
    interrupt: &Interrupt,
    context: Context<'_>,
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
    let settings = Settings::new(resolved.root.clone(), config.tzpath.clone());
    let mut listing = Listing::new(
        resolved.root,
        PatternSource::Settings(&settings),
        &config.git,
    );
    if args.rebuild_retrieval || args.snapshot {
        let Run { result, notices } =
            retrieval::rebuild_retrieval(&mut listing, &settings, true, args.snapshot, context);
        for notice in notices {
            if notice.level() == Level::Warning {
                output.event(&notice)?;
            }
        }
        let stats = result?;
        if let Some(snapshot_id) = &stats.snapshot_id {
            output.data(snapshot_id)?;
        }
        output.status(&format!(
            "Rebuilt retrieval index: {} pages, {} chunks, {} entities, {} edges.",
            stats.pages, stats.chunks, stats.entities, stats.edges
        ))?;
        return Ok(CommandOutcome::Success);
    }
    let name = args.name.as_deref().unwrap_or_default();
    let pinned = clock::pinned_now(config)?;
    let Run { result, notices } = if args.check {
        update::check(&mut listing, &settings, name, pinned, context)
    } else {
        update::write(&mut listing, &settings, name, pinned, context)
    };
    let stopped = !args.check && matches!(result, Err(update::UpdateError::Interrupted(_)));
    let said = said(&notices, args.full, args.check, stopped, interrupt.signal());
    said.print(output, interrupt)?;
    let files = result?;
    let count = files.len();
    let plural = if count == 1 { "" } else { "s" };
    if files.is_empty()
        && !notices
            .iter()
            .any(|notice| matches!(notice, Notice::WriteSkip { .. }))
    {
        output.status("Nothing to update.")?;
        return Ok(CommandOutcome::Success);
    }
    if !args.check {
        output.status(&format!("Updated {count} file{plural}."))?;
        return Ok(CommandOutcome::Success);
    }
    for path in &files {
        output.data(&format!("Would update: {path}"))?;
    }
    output.status(&format!(
        "\n{count} file{plural} would change (run without --check to apply)."
    ))?;
    Ok(CommandOutcome::Negative)
}

/// Returns what `update` prints on stderr of its run's `notices`, under
/// `--full` where `full` is set and in a check where `check` is set, where
/// `stopped` is set for a write a signal stopped, and whether it ends there,
/// with `signal` the signal that arrived, if one has.
///
/// Under `--full` each notice prints as its description says it, worded as
/// pending in a check, and otherwise they are condensed, as v1 condenses
/// them. A command ends once a signal has arrived ([`Interrupt::ends`]).
/// A write a signal stopped reports only its diagnostics, even if some
/// files were written before the signal.
fn said(notices: &[Notice], full: bool, check: bool, stopped: bool, signal: Option<c_int>) -> Said {
    let kept: Vec<Notice>;
    let notices = if stopped {
        kept = notices
            .iter()
            .filter(|notice| !condense::changes_a_file(notice))
            .cloned()
            .collect();
        &kept
    } else {
        notices
    };
    let lines = if full && check {
        notices
            .iter()
            .map(|notice| Line::of(notice, condense::check_line(notice)))
            .collect()
    } else if full {
        notices.iter().map(Line::notice).collect()
    } else {
        condense::condense(notices, condense::POINTER, |_| false, check)
    };
    Said {
        lines,
        ended: Interrupt::ends(signal),
    }
}
