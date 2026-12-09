//! The `lint` command: the issues of a wiki on stdout, which set the exit
//! status, and its notes on stderr, which never do.

use std::ffi::c_int;
use std::path::PathBuf;

use clap::Args;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use signal_hook::consts::SIGTERM;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::lint;
use wiki_core::lint::Issue;
use wiki_core::notice::Notice;
use wiki_core::root::Inside;
use wiki_core::root::Places;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;

use crate::app::clock;
use crate::app::condense;
use crate::app::condense::Said;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::config::Config;
use crate::interrupt::Interrupt;

/// The arguments of `lint`.
#[derive(Debug, Args)]
#[command(
    about = "Check wiki health.",
    long_about = "Check wiki health.\n\n\
        Two severities on two streams: issues print to stdout and gate the exit code (1 \
        when any are found, 0 when the wiki is clean, 2 on a command error -- an \
        unresolvable wiki, a bad subtree, a refused hook); notes print to stderr and never \
        affect the exit code. Issues are lint's product, so every issue prints by default; \
        notes are advisory, so a note kind that repeats condenses to one count line (--full \
        lists every note), and --count condenses the run to the closing summary. The prose \
        report is for humans -- a script must branch on the exit code or read --json (one \
        document on stdout carrying every finding typed, with an explicit severity and \
        kind), never parse the prose streams."
)]
pub(crate) struct LintArgs {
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
    #[arg(
        long,
        help = "Print every note line instead of one count line per repeated kind."
    )]
    full: bool,
    #[arg(long, help = "Print only the closing issue/note summary.")]
    count: bool,
    #[arg(
        long,
        help = "Emit one JSON document on stdout (typed findings with severities) \
            instead of the prose report; the exit-code contract is unchanged."
    )]
    json: bool,
}

/// Runs the `lint` command: prints each issue and a closing summary, and
/// exits 1 where there is an issue, as v1 does.
///
/// The options are checked in v1's order, before the wiki is found: an
/// empty `--path`, `--full` given with `--count`, then `--json` given with
/// either. The run's notes print on stderr before the issues, a failure
/// after them: each as it is under `--full`, and otherwise condensed, as v1
/// condenses them, but under `--count` and `--json`, which print none.
/// Once a signal has arrived it prints no answer ([`said`]). The notes of
/// the wiki's resolution, printed
/// as it resolves, count among the notes of the summary and of the JSON
/// document, ahead of the run's.
pub(crate) fn run(
    output: &mut Output,
    args: &LintArgs,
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
    if args.json && (args.full || args.count) {
        return Err(CommandError::JsonWithOutputMode);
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
    let places = Places {
        cwd: config.cwd.as_deref(),
        home: config.user_home.as_deref(),
        config_dir: config.config_dir.as_deref(),
    };
    let Run { result, notices } = lint::lint(
        &mut listing,
        &settings,
        name,
        places,
        &config.tzpath,
        pinned,
        context,
    );
    let said = said(&notices, args, interrupt.signal());
    for line in &said.lines {
        output.notice(line)?;
    }
    if said.ended {
        return Err(CommandError::Interrupted);
    }
    let issues = result?;
    let mut notes = resolved.notices;
    notes.extend(notices);
    if args.json {
        let options = DumpOptions {
            indent: Some(2),
            ensure_ascii: false,
            ..DumpOptions::default()
        };
        output.data(&json::dumps(&document(&issues, &notes), options))?;
        return Ok(outcome(&issues));
    }
    let note_count = notes.len();
    let note_s = if note_count == 1 { "" } else { "s" };
    if issues.is_empty() {
        let summary = if note_count == 0 {
            "No issues found.".to_owned()
        } else {
            format!("No issues found ({note_count} note{note_s}).")
        };
        output.data(&summary)?;
        return Ok(CommandOutcome::Success);
    }
    if !args.count {
        for issue in &issues {
            output.data(issue.text())?;
        }
    }
    let issue_count = issues.len();
    let issue_s = if issue_count == 1 { "" } else { "s" };
    let summary = if note_count == 0 {
        format!("{issue_count} issue{issue_s} found.")
    } else {
        format!("{issue_count} issue{issue_s}, {note_count} note{note_s}.")
    };
    if args.count {
        output.data(&summary)?;
    } else {
        output.data(&format!("\n{summary}"))?;
    }
    Ok(CommandOutcome::Negative)
}

/// Returns what `lint` run with `args` prints on stderr of its run's
/// `notices`, and whether it ends there, with `signal` the signal that
/// arrived, if one has.
///
/// Under `--full` each note prints as its description says it; under
/// `--count` or `--json`, or after SIGTERM, none prints; and otherwise they
/// are condensed, as v1 condenses them. A command ends once a signal has
/// arrived ([`Interrupt::ends`]).
fn said(notices: &[Notice], args: &LintArgs, signal: Option<c_int>) -> Said {
    // NOTE: v1 streams each note under `--full`, and otherwise holds them
    // until the command ends, which SIGTERM, with no handler in v1, never
    // lets it reach.
    let lines = if args.full {
        notices.iter().map(Notice::description).collect()
    } else if args.count || args.json || (signal == Some(SIGTERM)) {
        Vec::new()
    } else {
        condense::condense_notes(notices)
    };
    Said {
        lines,
        ended: Interrupt::ends(signal),
    }
}

/// Returns the document `lint --json` writes for `issues` and `notes`, as
/// v1's `_lint_document` builds it: the row of each issue and each note, in
/// order, and the count of each.
fn document(issues: &[Issue], notes: &[Notice]) -> Value {
    let count = |rows: usize| Value::Int(Int::from(rows));
    Value::Dict(vec![
        (
            "issues".to_owned(),
            Value::List(issues.iter().map(Issue::row).collect()),
        ),
        (
            "notes".to_owned(),
            Value::List(notes.iter().map(Notice::row).collect()),
        ),
        (
            "summary".to_owned(),
            Value::Dict(vec![
                ("issues".to_owned(), count(issues.len())),
                ("notes".to_owned(), count(notes.len())),
            ]),
        ),
    ])
}

/// Returns the outcome of a run that found `issues`: no where there is one.
fn outcome(issues: &[Issue]) -> CommandOutcome {
    if issues.is_empty() {
        CommandOutcome::Success
    } else {
        CommandOutcome::Negative
    }
}

#[cfg(test)]
mod tests {
    use signal_hook::consts::SIGINT;
    use test_case::test_case;

    use super::*;

    /// Checks that a signal ends the command once its notes are said: after
    /// SIGTERM none prints but under `--full`, which v1 streams, and after
    /// SIGINT they print condensed, as v1 prints what it holds.
    #[test_case(None, false, false ; "no signal")]
    #[test_case(Some(SIGINT), false, false ; "sigint")]
    #[test_case(Some(SIGTERM), false, true ; "sigterm")]
    #[test_case(Some(SIGTERM), true, false ; "sigterm under full")]
    fn a_signal_ends_the_command_after_its_notes(signal: Option<c_int>, full: bool, silent: bool) {
        let args = LintArgs {
            name: None,
            path: None,
            full,
            count: false,
            json: false,
        };
        let notes = [Notice::DescMissing {
            path: "a.md".to_owned(),
        }];
        let said = said(&notes, &args, signal);
        let lines = if silent {
            Vec::new()
        } else {
            vec![notes[0].description()]
        };
        assert_eq!(said.lines, lines);
        assert_eq!(said.ended, signal.is_some());
    }
}
