//! The `update` command: the files a plan of the wiki changes, written, or
//! listed under `--check`.

use std::path::PathBuf;

use clap::Args;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use signal_hook::consts::SIGTERM;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::notice::Notice;
use wiki_core::root::Inside;
use wiki_core::settings::Settings;
use wiki_core::update;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::app::clock;
use crate::app::condense;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::config::Config;
use crate::interrupt::Interrupt;

/// The arguments of `update`.
#[derive(Debug, Args)]
#[command(
    about = "Update wiki files.",
    long_about = "Update wiki files.\n\n\
        Rewrites whatever drifted from the generated form: index links, frontmatter \
        fields, and CRLF line endings. Restores a missing .wiki/settings.json ({}) and \
        prunes broken links, announcing each removal. Narrations condense to one count \
        line per category by default, a lone skip keeping its own line, which names \
        the file; --full prints every line. Exits 0 after a successful run; with \
        --check, writes nothing and exits 1 when changes are pending, and a command \
        error exits 2 -- so a gate reading --check's 1 as pending drift never reads a \
        failed run as one. A missing .wiki/settings.json that git still holds is not \
        restored: the command stops and says to restore it from git."
)]
pub(crate) struct UpdateArgs {
    // The name is taken as UTF-8, as the resolution reads it, so a name
    // that is not is a usage error where v1 resolves it (D16).
    #[arg(help = "Restrict scope to named subtree (relative path).")]
    name: Option<String>,
    // An empty value is taken, so the command refuses it in v1's words.
    #[arg(
        long,
        allow_hyphen_values = true,
        value_parser = OsStringValueParser::new().map(PathBuf::from),
        help = "Wiki root directory. Defaults to the enclosing wiki root (the \
            ancestor declaring .wiki/settings.json, else the outermost _index.md \
            chain), else {cwd}/wiki/."
    )]
    path: Option<PathBuf>,
    #[arg(long, help = "Report files that would change without writing them.")]
    check: bool,
    #[arg(
        long,
        help = "Print every narration line instead of per-category counts."
    )]
    full: bool,
    #[arg(
        long,
        help = "Print one line per narration category: its count, or a lone skip \
            (the default)."
    )]
    count: bool,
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
/// said. After SIGTERM it prints no condensed notices, since SIGTERM ends
/// v1 before it prints the notices it holds.
pub(crate) fn run(
    output: &mut Output,
    args: &UpdateArgs,
    config: &Config,
    interrupt: &Interrupt,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    root::refuse_empty_path(args.path.as_deref())?;
    if args.full && args.count {
        return Err(CommandError::ExclusiveOptions {
            first: "--full",
            second: "--count",
        });
    }
    let resolved = root::resolve(
        output,
        config,
        args.path.as_deref(),
        Inside::Resolve,
        context,
    )?;
    let settings = Settings::new(resolved.root.clone(), config.tzpath.clone());
    let mut listing = Listing::new(
        resolved.root,
        PatternSource::Settings(&settings),
        &config.git,
    );
    let name = args.name.as_deref().unwrap_or_default();
    let pinned = clock::pinned_now(config)?;
    let Run { result, notices } = if args.check {
        update::check(&mut listing, &settings, name, pinned, context)
    } else {
        update::write(&mut listing, &settings, name, pinned, context)
    };
    // NOTE: v1 streams each notice under `--full`, and otherwise holds them
    // until the command ends, which SIGTERM, with no handler in v1, never
    // lets it reach.
    let lines = if args.full && args.check {
        notices.iter().map(condense::check_line).collect()
    } else if args.full {
        notices.iter().map(Notice::description).collect()
    } else if interrupt.signal() == Some(SIGTERM) {
        Vec::new()
    } else {
        condense::condense(&notices, condense::POINTER, |_| false, args.check)
    };
    for line in lines {
        output.notice(&line)?;
    }
    let files = result?;
    let count = files.len();
    let plural = if count == 1 { "" } else { "s" };
    if !args.check {
        if files.is_empty() {
            output.status("Nothing to update.")?;
        } else {
            output.status(&format!("Updated {count} file{plural}."))?;
        }
        return Ok(CommandOutcome::Success);
    }
    if files.is_empty() {
        output.status("Nothing to update.")?;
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
