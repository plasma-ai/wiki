//! The `_probe` command, which answers for one function at a time.

use std::error::Error;
use std::io;
use std::io::BufRead as _;

use clap::Args;
use serde_json::Value;
use serde_json::json;

use crate::command::CommandError;
use crate::command::CommandOutcome;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;
use crate::command::probe::request::Request;
use crate::output::Output;

mod format;
mod pytext;
mod request;
mod yaml;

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

/// What a function did with the arguments of one request.
enum ProbeOutcome {
    /// The function returned the value, in the form Python's own value has
    /// as JSON.
    Returned(Value),
    /// The function returned a value that a `serde_json` value does not
    /// hold, an integer past 64 bits or a NaN, as the JSON text the engine's
    /// own writer gives the form Python's value has.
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
    /// of the pattern.
    IndexError,
    /// `UnicodeDecodeError`, which a read raises for bytes that do not
    /// decode.
    UnicodeDecodeError,
    /// `ValueError`, which a reader of JSON raises for a text it refuses.
    ValueError,
    /// `json.JSONDecodeError`, which a reader of JSON raises for a syntax
    /// error.
    JSONDecodeError,
    /// `RecursionError`, which Python's reader of JSON raises for a text
    /// nested deeper than its stack.
    RecursionError,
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
            Self::RecursionError => "RecursionError",
        }
    }
}

/// Runs the `_probe` command.
pub(crate) fn run(output: &mut Output, args: &ProbeArgs) -> Result<CommandOutcome, CommandError> {
    if args.list {
        for entry in entries() {
            let line = json!({"name": entry.name, "rust": (entry.home)()});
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
        let answer = match answer(line.strip_suffix(b"\n").unwrap_or(&line)) {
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
        .chain(pytext::unicode::ENTRIES)
        .chain(pytext::re::ENTRIES)
        .chain(pytext::text::ENTRIES)
        .chain(pytext::repr::ENTRIES)
        .chain(pytext::codec::ENTRIES)
        .chain(pytext::float::ENTRIES)
        .chain(pytext::json::ENTRIES)
        .chain(yaml::ENTRIES)
}

/// Answers the request one line of stdin holds.
fn answer(line: &[u8]) -> Result<ProbeOutcome, InvalidRequestError> {
    let request = Request::parse(line)?;
    let entry = entries()
        .find(|entry| entry.name == request.name())
        .ok_or_else(|| InvalidRequestError::UnknownName(request.name().to_owned()))?;
    let mut arguments = request.arguments();
    let outcome = (entry.answer)(&mut arguments)?;
    arguments.finish()?;
    Ok(outcome)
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
