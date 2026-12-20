//! The `new` command: the index of a folder, written with an authored desc
//! and content, and wired into the wiki by a sweep of its parent.

use std::ffi::OsString;
use std::ffi::c_int;
use std::path::PathBuf;

use clap::Args;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::new;
use wiki_core::notice::Notice;
use wiki_core::root::Inside;
use wiki_core::settings::Settings;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_pytext::path;

use crate::app::clock;
use crate::app::condense;
use crate::app::condense::Said;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::config::Config;
use crate::interrupt::Interrupt;

/// The arguments of `new`.
#[derive(Debug, Args)]
#[command(
    about = "Create an indexed folder with an authored desc and content",
    long_about = "Create an indexed folder with an authored desc and content\n\n\
        The generator for deliberate index creation: it refuses to emit without both \
        inputs, since descriptions and content are authored, never auto-stubbed -- a \
        mechanically generated adoption lands lint-complete instead of hiding a \
        hand-fill step. Creates the folder when missing (an existing folder of raw \
        files is the expected shape; the parent must already be indexed), writes its \
        _index.md carrying the desc and content, and runs a scoped update on the \
        parent folder so the new row -- desc included -- wires in the same pass. The \
        sweep covers the parent's whole subtree (the entire wiki for a top-level \
        folder), so pending maintenance in that scope -- adoptions, prunes -- lands in \
        the same run."
)]
pub(crate) struct NewArgs {
    // The name and the two inputs are taken as given, so one that is not
    // UTF-8 is refused in v1's words once the options are checked.
    #[arg(
        value_parser = OsStringValueParser::new(),
        help = "Folder to create and index (relative path below the wiki root)"
    )]
    name: OsString,
    // An empty value is taken, so the command refuses it in v1's words.
    #[arg(
        long,
        value_parser = OsStringValueParser::new().map(PathBuf::from),
        help = "Wiki root directory. Defaults to the enclosing wiki root (the \
            ancestor declaring .wiki/settings.json, else the outermost _index.md \
            chain), else {cwd}/wiki/"
    )]
    path: Option<PathBuf>,
    #[arg(
        long,
        allow_hyphen_values = true,
        value_parser = OsStringValueParser::new(),
        help = "Authored description for the index frontmatter"
    )]
    desc: OsString,
    #[arg(
        long,
        allow_hyphen_values = true,
        value_parser = OsStringValueParser::new(),
        help = "Authored content for the section below the *** delimiter"
    )]
    content: OsString,
}

/// Runs the `new` command: writes the index of the folder the name names
/// and sweeps its parent, then says on stderr which index it made, as v1
/// does.
///
/// The arguments are checked in v1's order, before the wiki is found: an
/// empty `--path`, then the name, `--desc` and `--content`, each refused
/// where it is not UTF-8, since each lands in a file every writer encodes
/// as UTF-8. A `--path` inside a wiki is refused, as the name is read from
/// the wiki's root. The sweep's notices print on stderr before the index's
/// path or the failure, condensed as a write's. Where a kind that changes no
/// file is counted, a closing line names the check that lists each notice,
/// unless the only such kind is the files edited during the run: only a
/// write meets those, and their count line names its own remedy. Once a
/// signal has arrived it prints no answer, and a sweep the signal stopped
/// says none of its plan's changes ([`said`]).
pub(crate) fn run(
    output: &mut Output,
    args: &NewArgs,
    config: &Config,
    interrupt: &Interrupt,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    root::refuse_empty_path(args.path.as_deref())?;
    let name = utf8("NAME", &args.name)?;
    let desc = utf8("--desc", &args.desc)?;
    let content = utf8("--content", &args.content)?;
    let resolved = root::resolve(
        output,
        config,
        args.path.as_deref(),
        Inside::Refuse,
        context,
    )?;
    let links = TrackedLinks::new(&config.git, context);
    root::refuse_linked(
        config,
        args.path.as_deref(),
        &resolved.root,
        Writes::Cache,
        &links,
    )?;
    let settings = Settings::new(resolved.root.clone(), config.tzpath.clone());
    let mut listing = Listing::new(
        resolved.root,
        PatternSource::Settings(&settings),
        &config.git,
    );
    let pinned = clock::pinned_now(config)?;
    let Run { result, notices } = new::new(
        &mut listing,
        &settings,
        name,
        desc,
        content,
        pinned,
        context,
    );
    let stopped = matches!(result, Err(new::NewError::Interrupted(_)));
    let said = said(&notices, stopped, interrupt.signal());
    said.print(output, interrupt)?;
    let created = result?;
    output.status(&format!("Created {}.", path::diagnostic(created.as_str())))?;
    Ok(CommandOutcome::Success)
}

/// Returns what `new` prints on stderr of its run's `notices`, where
/// `stopped` is set for a run a signal stopped, and whether it ends there,
/// with `signal` the signal that arrived, if one has.
///
/// The notices are condensed as a write's, closed by the line that names
/// the check that lists each notice, which a count of the files edited
/// during the run alone does not draw. A command ends once a signal has
/// arrived ([`Interrupt::ends`]). A sweep a signal stopped may have written
/// any part of its plan, so no notice of a change is said, as `update`
/// says none.
fn said(notices: &[Notice], stopped: bool, signal: Option<c_int>) -> Said {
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
    let lines = condense::condense(
        notices,
        condense::CHECK_POINTER,
        |notice| matches!(notice, Notice::WriteSkip { .. }),
        false,
    );
    Said {
        lines,
        ended: Interrupt::ends(signal),
    }
}

/// Returns `value`, the argument `option` names, as text.
///
/// # Errors
///
/// Returns [`CommandError::NotUtf8`] where it is not UTF-8.
fn utf8<'v>(option: &'static str, value: &'v OsString) -> Result<&'v str, CommandError> {
    value.to_str().ok_or(CommandError::NotUtf8 { option })
}

#[cfg(test)]
mod tests {
    use signal_hook::consts::SIGINT;
    use signal_hook::consts::SIGTERM;
    use test_case::test_case;

    use super::*;

    /// Returns a notice that the file `path` changed during the sweep.
    fn skipped(path: &str) -> Notice {
        Notice::WriteSkip {
            path: path.to_owned(),
        }
    }

    /// Returns a notice that the page `path` is skipped for its name.
    fn invalid(path: &str) -> Notice {
        Notice::NameSkip {
            path: path.to_owned(),
            reason: "spaces".to_owned(),
        }
    }

    /// Checks that a lone file edited during the sweep keeps its own line,
    /// that two count into one line that draws no pointer, since the check
    /// it names never meets such a file, and that another counted kind
    /// beside them draws it, as v1's `new` prints them.
    #[test_case(
        &[skipped("a.md")],
        &["Skipping a.md: changed during update; re-run `wiki update`"] ;
        "one skip"
    )]
    #[test_case(
        &[skipped("a.md"), skipped("b.md")],
        &["Skipped 2 concurrently-edited files (re-run `wiki update`)"] ;
        "two skips"
    )]
    #[test_case(
        &[skipped("a.md"), invalid("a b.md"), skipped("b.md"), invalid("c d.md")],
        &[
            "Skipped 2 concurrently-edited files (re-run `wiki update`)",
            "Skipped 2 invalid names",
            condense::CHECK_POINTER,
        ] ;
        "two skips and two invalid names"
    )]
    fn a_skip_is_counted_but_not_pointed_to(notices: &[Notice], lines: &[&str]) {
        assert_eq!(said(notices, false, None).texts(), lines);
    }

    /// Checks that a signal ends the command once its notices are said,
    /// after either signal condensed, as v1 prints what it holds once the
    /// run has unwound.
    #[test_case(None, &["Skipping a.md: changed during update; re-run `wiki update`"], false ; "no signal")]
    #[test_case(Some(SIGINT), &["Skipping a.md: changed during update; re-run `wiki update`"], true ; "sigint")]
    #[test_case(Some(SIGTERM), &["Skipping a.md: changed during update; re-run `wiki update`"], true ; "sigterm")]
    fn a_signal_ends_the_command_after_its_notices(
        signal: Option<c_int>,
        lines: &[&str],
        ended: bool,
    ) {
        let said = said(&[skipped("a.md")], false, signal);
        assert_eq!(said.texts(), lines);
        assert_eq!(said.ended, ended);
    }

    /// Checks that a sweep a signal stopped says none of its plan's changes,
    /// and still says what it skipped, with the pointer its counts draw.
    #[test]
    fn a_stopped_sweep_says_no_change() {
        let notices = [
            Notice::PageAdopt {
                path: "a.md".to_owned(),
                title: None,
            },
            invalid("a b.md"),
            invalid("c d.md"),
        ];
        let said = said(&notices, true, Some(SIGINT));
        assert_eq!(
            said.texts(),
            ["Skipped 2 invalid names", condense::CHECK_POINTER]
        );
        assert!(said.ended);
    }
}
