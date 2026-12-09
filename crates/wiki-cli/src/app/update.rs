//! The `update` command: the files a plan of the wiki changes, written, or
//! listed under `--check`.

use std::ffi::c_int;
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
use crate::app::condense::Said;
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
/// said. Once a signal has arrived it prints no answer ([`said`]).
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
    let said = said(&notices, args.full, args.check, interrupt.signal());
    for line in &said.lines {
        output.notice(line)?;
    }
    if said.ended {
        return Err(CommandError::Interrupted);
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

/// Returns what `update` prints on stderr of its run's `notices`, under
/// `--full` where `full` is set and in a check where `check` is set, and
/// whether it ends there, with `signal` the signal that arrived, if one has.
///
/// Under `--full` each notice prints as its description says it, worded as
/// pending in a check, and otherwise they are condensed, as v1 condenses
/// them; after SIGTERM none prints but under `--full`. A command ends once a
/// signal has arrived ([`Interrupt::ends`]).
fn said(notices: &[Notice], full: bool, check: bool, signal: Option<c_int>) -> Said {
    // NOTE: v1 streams each notice under `--full`, and otherwise holds them
    // until the command ends, which SIGTERM, with no handler in v1, never
    // lets it reach.
    let lines = if full && check {
        notices.iter().map(condense::check_line).collect()
    } else if full {
        notices.iter().map(Notice::description).collect()
    } else if signal == Some(SIGTERM) {
        Vec::new()
    } else {
        condense::condense(notices, condense::POINTER, |_| false, check)
    };
    Said {
        lines,
        ended: Interrupt::ends(signal),
    }
}

#[cfg(test)]
mod tests {
    use signal_hook::consts::SIGINT;
    use test_case::test_case;

    use super::*;

    /// Returns a notice that the file `path` changed during the write.
    fn skipped(path: &str) -> Notice {
        Notice::WriteSkip {
            path: path.to_owned(),
        }
    }

    /// Checks that a lone file edited during a write keeps its own line, and
    /// that two count into one line the pointer to `--full` closes, as v1's
    /// `update` prints them.
    #[test_case(&["a.md"], &["Skipping a.md: changed during update; re-run `wiki update`"] ; "one")]
    #[test_case(
        &["a.md", "b.md"],
        &["Skipped 2 concurrently-edited files (re-run `wiki update`)", condense::POINTER] ;
        "two"
    )]
    fn a_skip_is_counted_and_pointed_to(paths: &[&str], lines: &[&str]) {
        let notices: Vec<Notice> = paths.iter().map(|path| skipped(path)).collect();
        assert_eq!(said(&notices, false, false, None).lines, lines);
    }

    /// Checks that a signal ends the command once its notices are said: after
    /// SIGTERM none prints but under `--full`, which v1 streams, and after
    /// SIGINT they print condensed, as v1 prints what it holds.
    #[test_case(None, false, &["Skipping a.md: changed during update; re-run `wiki update`"], false ; "no signal")]
    #[test_case(Some(SIGINT), false, &["Skipping a.md: changed during update; re-run `wiki update`"], true ; "sigint")]
    #[test_case(Some(SIGTERM), false, &[], true ; "sigterm")]
    #[test_case(Some(SIGTERM), true, &["Skipping a.md: changed during update; re-run `wiki update`"], true ; "sigterm under full")]
    fn a_signal_ends_the_command_after_its_notices(
        signal: Option<c_int>,
        full: bool,
        lines: &[&str],
        ended: bool,
    ) {
        let said = said(&[skipped("a.md")], full, false, signal);
        assert_eq!(said.lines, lines);
        assert_eq!(said.ended, ended);
    }
}
