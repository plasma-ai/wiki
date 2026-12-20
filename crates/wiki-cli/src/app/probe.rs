//! The `_probe` command, which answers for one function at a time.

use std::error::Error;
use std::io;
use std::io::BufRead as _;

use clap::Args;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use wiki_core::Context;
use wiki_core::read::ReadError;
use wiki_core::root::Places;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Match;
use wiki_pytext::re::Pattern;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::probe::format::patterns::Operation;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::request::Request;
use crate::config::Config;

mod apply;
mod cli;
mod format;
mod glob;
mod link;
mod lint;
mod map;
mod name;
mod notice;
mod plan;
mod pytext;
mod request;
mod settings;
mod stamp;
mod walk;
mod yaml;

/// The key that marks a value JSON has no form for, as the spec states: a
/// tuple, a set or a mapping.
const TAG: &str = "~";

/// The mark of a tuple.
const TUPLE: &str = "tuple";

/// The mark of a mapping.
const MAP: &str = "map";

/// Answer for single functions of the engine, for a differential harness
///
/// Reads one request from each line of stdin, a JSON object that names a
/// function and its arguments, and writes one line of JSON for it to stdout:
/// what the function returned, or why the request is not one the probe takes.
/// The answer to a request is written before the next request is read.
#[derive(Debug, Args)]
pub(crate) struct ProbeArgs {
    /// List the functions the probe answers for and read no request
    #[arg(long)]
    list: bool,
}

/// One function the probe answers for.
struct ProbeEntry {
    /// The name a request asks for the function under.
    name: &'static str,
    /// Returns the Rust path of the function, or of the static it reads.
    home: fn() -> &'static str,
    /// Calls the function on the arguments of one request.
    answer: fn(&mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError>,
}

/// One pattern the probe answers for.
struct PatternEntry {
    /// The name a request asks for the pattern under.
    name: &'static str,
    /// The Rust path of the static or the function that holds the pattern.
    home: &'static str,
    /// Returns the text of the pattern; `None` for a pattern built for the
    /// key of each request, whose answer holds the text.
    text: Option<fn() -> &'static str>,
    /// Returns the flags the pattern is compiled under.
    flags: fn() -> Flags,
    /// The operations of Python's `re` an answer holds: those v1 calls on
    /// the pattern.
    operations: &'static [Operation],
    /// Runs the operations on the arguments of one request.
    answer: fn(&mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError>,
}

/// What a function did with the arguments of one request.
enum ProbeOutcome {
    /// The function returned the value, in the form Python's own value has
    /// as JSON.
    Returned(Value),
    /// The function returned a value that a `serde_json` value does not
    /// hold, an integer past 64 bits, as the JSON text the engine's own
    /// writer gives the form Python's value has.
    Written(String),
    /// The function raised where Python raises: the exception Python raises
    /// there, with the text the engine gives it.
    Raised {
        /// The exception.
        exception: PythonException,
        /// Its text.
        text: String,
    },
    /// The engine does not run the input, for the reason its message
    /// gives.
    Refused(String),
}

/// An exception of Python's that an answer names.
#[derive(Clone, Copy)]
#[expect(
    clippy::enum_variant_names,
    reason = "each variant is named as the class of Python's it stands for"
)]
enum PythonException {
    /// `re.PatternError`, the error of `re` for a pattern or a replacement it
    /// does not take.
    PatternError,
    /// `IndexError`, which `re` raises for a replacement that names no group
    /// of the pattern, and an index past the end of a text or a list
    /// raises.
    IndexError,
    /// `UnicodeDecodeError`, which a read raises for bytes that do not
    /// decode.
    UnicodeDecodeError,
    /// `ValueError`, which a reader of JSON raises for a text it refuses,
    /// `os.path.realpath` for a path that holds a NUL, and `int` for a
    /// number of a pattern longer than it reads.
    ValueError,
    /// `json.JSONDecodeError`, which a reader of JSON raises for a syntax
    /// error.
    JSONDecodeError,
    /// v1's `PageDecodeError`, which a read of a wiki's file raises for
    /// bytes that do not decode.
    PageDecodeError,
    /// `PermissionError`, the `OSError` of a call the system does not
    /// permit.
    PermissionError,
    /// `NotADirectoryError`, the `OSError` of a folder's call on a path
    /// that is no folder.
    NotADirectoryError,
    /// `IsADirectoryError`, the `OSError` of a file's call on a path that
    /// is a folder.
    IsADirectoryError,
    /// `OSError` itself, for an error of the system that Python gives no
    /// subclass of its own, such as a loop of links.
    OSError,
    /// `FileNotFoundError`, which v1 raises for a name no entry or no
    /// folder of a wiki answers to.
    FileNotFoundError,
}

impl PythonException {
    /// Returns the name of the exception's type, as Python spells it.
    fn name(self) -> &'static str {
        match self {
            Self::PatternError => "PatternError",
            Self::IndexError => "IndexError",
            Self::UnicodeDecodeError => "UnicodeDecodeError",
            Self::ValueError => "ValueError",
            Self::JSONDecodeError => "JSONDecodeError",
            Self::PageDecodeError => "PageDecodeError",
            Self::PermissionError => "PermissionError",
            Self::NotADirectoryError => "NotADirectoryError",
            Self::IsADirectoryError => "IsADirectoryError",
            Self::OSError => "OSError",
            Self::FileNotFoundError => "FileNotFoundError",
        }
    }

    /// Returns the class Python gives the `OSError` of `error`, which it
    /// picks by the error's number, for the errors a walk or a page's read
    /// meets on a path that is there: a walk and the probe's read take a
    /// path that is gone as no error.
    fn of_os_error(error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::PermissionDenied => Self::PermissionError,
            io::ErrorKind::NotADirectory => Self::NotADirectoryError,
            io::ErrorKind::IsADirectory => Self::IsADirectoryError,
            _ => Self::OSError,
        }
    }

    /// Returns the class of the exception v1 raises for `error`, the
    /// failure of a read of a wiki's file: its `PageDecodeError`, the
    /// `OSError` of the read, or the `ValueError` that refuses a file that
    /// is not regular.
    fn of_read_error(error: &ReadError) -> Self {
        match error {
            ReadError::Decode { .. } => Self::PageDecodeError,
            ReadError::Os { error, .. } => Self::of_os_error(error),
            ReadError::NotFile { .. } | ReadError::IndexLink { .. } => Self::ValueError,
        }
    }
}

/// Runs the `_probe` command.
///
/// A request read once a signal has asked the run to stop is not answered.
pub(crate) fn run(
    output: &mut Output,
    args: &ProbeArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    if args.list {
        for entry in entries() {
            let line = json!({"name": entry.name, "rust": (entry.home)()});
            output.data(&line.to_string())?;
        }
        for entry in pattern_entries() {
            let operations: Vec<&str> = entry
                .operations
                .iter()
                .map(|operation| operation.name())
                .collect();
            let mut line = json!({
                "name": entry.name,
                "rust": entry.home,
                "flags": letters((entry.flags)()),
                "operations": operations,
            });
            if let Some(text) = entry.text {
                line["pattern"] = Value::from(text());
            }
            output.data(&line.to_string())?;
        }
        return Ok(CommandOutcome::Success);
    }
    let mut stdin = io::stdin().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if stdin.read_until(b'\n', &mut line).map_err(ReadStdinError)? == 0 {
            return Ok(CommandOutcome::Success);
        }
        context.check_interrupt()?;
        let answer = match answer(line.strip_suffix(b"\n").unwrap_or(&line), config, context) {
            Ok(ProbeOutcome::Returned(value)) => json!({"returned": value}).to_string(),
            Ok(ProbeOutcome::Written(text)) => format!(r#"{{"returned":{text}}}"#),
            Ok(ProbeOutcome::Raised { exception, text }) => {
                json!({"raised": exception.name(), "text": text}).to_string()
            }
            Ok(ProbeOutcome::Refused(message)) => json!({"refused": message}).to_string(),
            Err(error) => json!({"invalid": chain(&error)}).to_string(),
        };
        output.data(&answer)?;
        // A harness lays a crash to the first request with no answer, so no
        // answer may wait in the buffer while the next request runs.
        output.flush()?;
    }
}

/// Returns every function the probe answers for, in the order `--list` prints
/// them.
fn entries() -> impl Iterator<Item = &'static ProbeEntry> {
    format::ENTRIES
        .iter()
        .chain(format::page::ENTRIES)
        .chain(format::index::ENTRIES)
        .chain(format::scan::ENTRIES)
        .chain(format::grammar::ENTRIES)
        .chain(format::scalar::ENTRIES)
        .chain(format::block::ENTRIES)
        .chain(format::span::ENTRIES)
        .chain(format::read::ENTRIES)
        .chain(format::write::ENTRIES)
        .chain(format::markdown::ENTRIES)
        .chain(pytext::unicode::ENTRIES)
        .chain(pytext::re::ENTRIES)
        .chain(pytext::text::ENTRIES)
        .chain(pytext::repr::ENTRIES)
        .chain(pytext::codec::ENTRIES)
        .chain(pytext::float::ENTRIES)
        .chain(pytext::json::ENTRIES)
        .chain(pytext::time::ENTRIES)
        .chain(pytext::difflib::ENTRIES)
        .chain(pytext::path::ENTRIES)
        .chain(yaml::ENTRIES)
        .chain(glob::ENTRIES)
        .chain(notice::ENTRIES)
        .chain(settings::ENTRIES)
        .chain(walk::ENTRIES)
        .chain(name::ENTRIES)
        .chain(link::ENTRIES)
        .chain(plan::ENTRIES)
        .chain(stamp::ENTRIES)
        .chain(apply::ENTRIES)
        .chain(lint::ENTRIES)
}

/// Returns every pattern the probe answers for, in the order `--list` prints
/// them, after the functions.
fn pattern_entries() -> impl Iterator<Item = &'static PatternEntry> {
    format::patterns::ENTRIES
        .iter()
        .chain(pytext::json::PATTERNS)
        .chain(cli::PATTERNS)
        .chain(glob::PATTERNS)
        .chain(settings::PATTERNS)
        .chain(walk::PATTERNS)
        .chain(map::PATTERNS)
        .chain(plan::PATTERNS)
        .chain(lint::PATTERNS)
}

/// Answers the request one line of stdin holds, for a function or for a
/// pattern.
fn answer(
    line: &[u8],
    config: &Config,
    context: Context<'_>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let request = Request::parse(line)?;
    let function = entries()
        .find(|entry| entry.name == request.name())
        .map(|entry| entry.answer);
    let pattern = pattern_entries()
        .find(|entry| entry.name == request.name())
        .map(|entry| entry.answer);
    let answer = function
        .or(pattern)
        .ok_or_else(|| InvalidRequestError::UnknownName(request.name().to_owned()))?;
    let places = Places {
        cwd: config.cwd.as_deref(),
        home: config.user_home.as_deref(),
    };
    let mut arguments = request.arguments(
        &config.tzpath,
        &config.temp,
        config.cwd.as_deref().ok(),
        places,
        &config.git,
        context,
    );
    let outcome = answer(&mut arguments)?;
    arguments.finish()?;
    Ok(outcome)
}

/// Returns the letters of `flags`, of `i`, `m`, `s` and `x` in that order.
fn letters(flags: Flags) -> String {
    let letters = [
        (flags.ignore_case, 'i'),
        (flags.multiline, 'm'),
        (flags.dot_all, 's'),
        (flags.verbose, 'x'),
    ];
    letters
        .into_iter()
        .filter_map(|(set, letter)| set.then_some(letter))
        .collect()
}

/// Returns how many code points of `text` come before the byte offset `at`:
/// the position Python gives where the engine gives `at`.
fn points(text: &str, at: usize) -> usize {
    text[..at].chars().count()
}

/// Returns a match, or none, as the spec states it.
fn found(pattern: &Pattern, text: &str, matched: Option<&Match<'_, '_>>) -> Value {
    matched.map_or(Value::Null, |matched| spelled(pattern, text, matched))
}

/// Returns a match as the spec states it: the span of each group by its
/// number, the whole match first, then each named group with its span, every
/// position a count of code points.
fn spelled(pattern: &Pattern, text: &str, matched: &Match<'_, '_>) -> Value {
    let spans: Vec<Value> = (0..=pattern.groups())
        .map(|group| {
            matched.span(group).map_or(Value::Null, |span| {
                json!([points(text, span.start), points(text, span.end)])
            })
        })
        .collect();
    let named: Vec<Value> = pattern
        .group_names()
        .map(|(name, group)| json!([name, spans[group]]))
        .collect();
    json!([spans, named])
}

/// Returns the `IndexError` Python raises for an index past a list's end, as
/// v1's split of a key line at its colon does for a line with none.
fn past_list() -> ProbeOutcome {
    ProbeOutcome::Raised {
        exception: PythonException::IndexError,
        text: "list index out of range".to_owned(),
    }
}

/// Returns a tuple of `items` in the form the spec states.
fn tuple(items: Vec<Value>) -> Value {
    let marked = [
        (TAG.to_owned(), Value::from(TUPLE)),
        ("items".to_owned(), Value::Array(items)),
    ];
    Value::Object(Map::from_iter(marked))
}

/// Returns the message of `error` and of each of its causes, as one line.
fn chain(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        text.push_str(": ");
        text.push_str(&error.to_string());
        cause = error.source();
    }
    text
}

/// A failed read of stdin.
#[derive(Debug, thiserror::Error)]
#[error("cannot read from stdin")]
pub(crate) struct ReadStdinError(#[source] io::Error);
