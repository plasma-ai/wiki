//! The `lint` command: the issues of a wiki on stdout, which set the exit
//! status, and its notes on stderr, which never do.

use clap::Args;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::lint;
use wiki_core::lint::Issue;
use wiki_core::notice::Notice;
use wiki_core::root::Inside;
use wiki_core::walk::Listing;
use wiki_pytext::json;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;

use crate::app::condense;
use crate::app::condense::Summary;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::JSON;
use crate::app::output::Line;
use crate::app::output::Output;
use crate::app::output::plural;
use crate::app::root;
use crate::app::root::RootArgs;
use crate::config::Config;
use crate::interrupt::Interrupt;

/// The arguments of `lint`.
#[derive(Debug, Args)]
#[command(
    about = "Check wiki health",
    long_about = "Check wiki health\n\n\
        Issues go to stdout. Notes go to stderr. A clean wiki exits 0, issues exit 1, and a \
        command error exits 2. Notes never change the exit code.\n\n\
        Use --full to list every note or --count for totals alone. For scripts, --json \
        writes a document with issues, notes and a summary. Each finding has a severity and \
        kind. A command error writes no report."
)]
pub(crate) struct LintArgs {
    #[arg(help = "Restrict scope to named subtree (relative path)")]
    name: Option<String>,
    #[command(flatten)]
    root: RootArgs,
    #[arg(
        long,
        help = "Print every note line instead of one count line per repeated kind"
    )]
    full: bool,
    #[arg(long, help = "Print only the closing issue/note summary")]
    count: bool,
    #[arg(
        long,
        help = "Emit one JSON document on stdout (typed findings with severities) \
            instead of the prose report; the exit-code contract is unchanged"
    )]
    json: bool,
}

/// Issues determine the exit status. Root discovery already printed its
/// notes, but the summary and JSON report must include them too.
pub(crate) fn run(
    output: &mut Output,
    args: &LintArgs,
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
    if args.json && (args.full || args.count) {
        return Err(CommandError::JsonWithOutputMode);
    }
    let resolved = root::resolve(output, config, path, Inside::Resolve, context)?;
    let settings = config.settings(resolved.root);
    let mut listing = Listing::from_settings(&settings, &config.git);
    let name = args.name.as_deref().unwrap_or_default();
    let Run { result, notices } = lint::lint(
        &mut listing,
        &settings,
        name,
        config.places(),
        &config.tzpath,
        pinned,
        context,
    );
    condense::print(output, interrupt, || {
        if args.count || args.json {
            Vec::new()
        } else if args.full {
            notices.iter().map(Line::notice).collect()
        } else {
            condense::grouped(&notices, Summary::Lint)
        }
    })?;
    let issues = result?;
    let mut notes = resolved.notices;
    notes.extend(notices);
    if args.json {
        output.data(&json::dumps(&document(&issues, &notes), JSON))?;
        return Ok(outcome(&issues));
    }
    let note_count = notes.len();
    let note_suffix = plural(note_count);
    if issues.is_empty() {
        let summary = if note_count == 0 {
            "No issues found.".to_owned()
        } else {
            format!("No issues found ({note_count} note{note_suffix}).")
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
    let issue_suffix = plural(issue_count);
    let summary = if note_count == 0 {
        format!("{issue_count} issue{issue_suffix} found.")
    } else {
        format!("{issue_count} issue{issue_suffix}, {note_count} note{note_suffix}.")
    };
    if args.count {
        output.data(&summary)?;
    } else {
        output.data(&format!("\n{summary}"))?;
    }
    Ok(CommandOutcome::Negative)
}

/// Keeps issues and notes in report order, followed by their counts.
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
