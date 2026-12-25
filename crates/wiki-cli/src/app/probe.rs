//! The `_probe` comparison protocol.
//!
//! Each line names one function or pattern and carries its arguments.
//! The catalog lists functions before patterns, in the order of the reference
//! implementation. Replies use Python's names, exception types and offsets.

use std::error::Error;
use std::io;
use std::io::BufRead as _;

use clap::Args;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use wiki_core::Context;
use wiki_core::read::ReadError;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Match;
use wiki_pytext::re::Pattern;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::output::WriteError;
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
mod tree;
mod walk;
mod yaml;

// Tuples, sets and ordered mappings carry their type beside an `items` array.
const TAG: &str = "~";
const TUPLE: &str = "tuple";
const MAP: &str = "map";

const LIST_INDEX_ERROR: &str = "list index out of range";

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

/// A function's wire name, Rust path and request handler.
struct ProbeEntry {
    name: &'static str,
    home: fn() -> &'static str,
    answer: fn(&mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError>,
}

/// A pattern and the Python `re` operations to compare.
struct PatternEntry {
    name: &'static str,
    home: &'static str,
    /// Key-dependent patterns return their source with each reply instead.
    text: Option<fn() -> &'static str>,
    flags: fn() -> Flags,
    operations: &'static [Operation],
    answer: fn(&mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError>,
}

/// A valid request can return a value, raise a Python exception or encounter
/// an input the engine refuses.
enum ProbeOutcome {
    Returned(Value),
    /// Pre-encoded JSON preserves integers too large for `serde_json::Value`.
    Written(String),
    Raised {
        exception: PythonException,
        text: String,
    },
    Refused(String),
}

/// Python exception classes carried by a reply.
#[derive(Clone, Copy)]
#[expect(
    clippy::enum_variant_names,
    reason = "the wire protocol uses Python's exception class names"
)]
enum PythonException {
    PatternError,
    IndexError,
    UnicodeDecodeError,
    ValueError,
    JSONDecodeError,
    PageDecodeError,
    PermissionError,
    NotADirectoryError,
    IsADirectoryError,
    OSError,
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

    /// Walks and page reads handle missing paths before mapping OS errors.
    fn of_os_error(error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::PermissionDenied => Self::PermissionError,
            io::ErrorKind::NotADirectory => Self::NotADirectoryError,
            io::ErrorKind::IsADirectory => Self::IsADirectoryError,
            _ => Self::OSError,
        }
    }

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
        list(output)?;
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
        let reply = match answer(line.strip_suffix(b"\n").unwrap_or(&line), config, context) {
            Ok(ProbeOutcome::Returned(value)) => json!({"returned": value}).to_string(),
            Ok(ProbeOutcome::Written(text)) => format!(r#"{{"returned":{text}}}"#),
            Ok(ProbeOutcome::Raised { exception, text }) => {
                json!({"raised": exception.name(), "text": text}).to_string()
            }
            Ok(ProbeOutcome::Refused(message)) => json!({"refused": message}).to_string(),
            Err(error) => json!({"invalid": chain(&error)}).to_string(),
        };
        output.data(&reply)?;
        // The harness attributes a crash to the first unanswered request.
        output.flush()?;
    }
}

/// Lists function and pattern metadata without reading stdin.
fn list(output: &mut Output) -> Result<(), WriteError> {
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
    Ok(())
}

/// Returns functions in catalog order.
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

/// Returns patterns in catalog order.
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

/// Dispatches a request and rejects any extra arguments.
fn answer(
    line: &[u8],
    config: &Config,
    context: Context<'_>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let request = Request::parse(line)?;
    let name = request.name.as_str();
    let answer = entries()
        .find(|entry| entry.name == name)
        .map(|entry| entry.answer)
        .or_else(|| {
            pattern_entries()
                .find(|entry| entry.name == name)
                .map(|entry| entry.answer)
        })
        .ok_or_else(|| InvalidRequestError::UnknownName(name.to_owned()))?;
    let mut arguments = request.arguments(config, context);
    let outcome = answer(&mut arguments)?;
    arguments.finish()?;
    Ok(outcome)
}

/// Returns enabled regex flags in catalog order.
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

/// Converts a byte offset to Python's code point index.
fn points(text: &str, at: usize) -> usize {
    text[..at].chars().count()
}

fn found(pattern: &Pattern, text: &str, matched: Option<&Match<'_, '_>>) -> Value {
    matched.map_or(Value::Null, |matched| spelled(pattern, text, matched))
}

/// Lists spans by number, starting with the whole match, then by name.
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

/// Mirrors Python's `IndexError`, including a key line split at a missing colon.
fn past_list() -> ProbeOutcome {
    ProbeOutcome::Raised {
        exception: PythonException::IndexError,
        text: LIST_INDEX_ERROR.to_owned(),
    }
}

fn tuple(items: Vec<Value>) -> Value {
    tagged(TUPLE, items)
}

fn mapping(pairs: Vec<Value>) -> Value {
    tagged(MAP, pairs)
}

fn tagged(kind: &str, items: Vec<Value>) -> Value {
    let marked = [
        (TAG.to_owned(), Value::from(kind)),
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
