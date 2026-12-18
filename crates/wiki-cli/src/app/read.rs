//! The `read` command, with v1's reading of its slice options (`parse_int`
//! and `parse_slice`).

use std::ffi::OsStr;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::iter;
use std::num::NonZeroUsize;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;
use std::str;
use std::sync::LazyLock;

use clap::ArgAction;
use clap::Args;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::notice::Level;
use wiki_core::read;
use wiki_core::read::ReadRequest;
use wiki_core::read::ReadResult;
use wiki_core::read::Slice;
use wiki_core::read::SourceLines;
use wiki_core::read::Unit;
use wiki_core::root::Inside;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::config::Config;

/// The one form a number of an option takes, as v1 states it: an optional
/// sign, then ASCII digits, with the leading zeros grouped apart from the
/// digits that carry the value.
pub(crate) static INTEGER: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new("([+-]?)0*([0-9]+)", Flags::default())
        .expect("the gateway should compile the integer")
});

/// The most digits a number of an option holds past its leading zeros:
/// those of the largest magnitude a signed 64-bit integer holds.
const INT64_DIGITS: usize = 19;

/// The most bytes of the text written at once: a write waits while the
/// reader takes nothing, and an interrupt is seen between two writes.
const PART: usize = 1 << 16;

/// The arguments of `read`.
#[derive(Debug, Args)]
#[command(
    about = "Return content for a named wiki entry",
    long_about = "Return content for a named wiki entry\n\n\
        Prints the content verbatim with no appended newline, so redirected \
        output round-trips byte-for-byte for LF files (reads normalize CRLF); a \
        slice keeps the frontmatter and appends a trailing newline."
)]
pub(crate) struct ReadArgs {
    // The name is taken as UTF-8, as the resolution reads it, so a name
    // that is not is a usage error where v1 resolves it (D16).
    #[arg(
        value_name = "NAME",
        required_unless_present = "range",
        help = "File or directory path(s) to read (relative to wiki root)"
    )]
    names: Vec<String>,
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
        short,
        long,
        allow_hyphen_values = true,
        help = "Slice the body by line range (0-indexed half-open; e.g. n:m, n:, :m)"
    )]
    lines: Option<OsString>,
    #[arg(
        short,
        long,
        allow_hyphen_values = true,
        help = "Slice the body by word range (0-indexed half-open; e.g. n:m, n:, :m)"
    )]
    words: Option<OsString>,
    #[arg(
        short,
        long,
        allow_hyphen_values = true,
        help = "Slice the body by character range (0-indexed half-open; e.g. n:m, n:, :m)"
    )]
    chars: Option<OsString>,
    #[arg(
        long,
        action = ArgAction::Append,
        num_args = 2,
        value_names = ["PATH", "FIRST:LAST"],
        help = "Read a 1-based inclusive physical line range from PATH (repeatable)"
    )]
    range: Vec<String>,
    #[arg(
        long,
        help = "Emit structured JSON results (for single or batched reads)"
    )]
    json: bool,
}

/// Runs the `read` command: prints the text of the entry a name names, or
/// the slice of its body one option names, as it is, with no line break
/// added, as v1 does.
///
/// The options are checked in v1's order, before the wiki is found: an empty
/// `--path`, then two slice options given together, then the slice. A
/// notice of a warning's level prints on stderr as v1's logging prints it
/// where no handler is set. The text is written in parts, so an interrupt
/// stops it between two, as it stops v1's write.
pub(crate) fn run(
    output: &mut Output,
    args: &ReadArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    root::refuse_empty_path(args.path.as_deref())?;
    let slice = slice(args)?;

    let batch_mode = args.names.len() > 1 || !args.range.is_empty() || args.json;
    if batch_mode && slice.is_some() {
        let slice_opt = if args.lines.is_some() {
            "--lines"
        } else if args.words.is_some() {
            "--words"
        } else {
            "--chars"
        };
        let other = if !args.range.is_empty() {
            "--range"
        } else if args.json {
            "--json"
        } else {
            "multiple paths"
        };
        return Err(CommandError::ExclusiveOptions {
            first: slice_opt,
            second: other,
        });
    }

    let range_requests = parse_range_args(&args.range)?;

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

    if batch_mode {
        let mut requests: Vec<ReadRequest<'_>> =
            Vec::with_capacity(args.names.len() + range_requests.len());
        for name in &args.names {
            requests.push(ReadRequest { name, range: None });
        }
        for (name, lines) in &range_requests {
            requests.push(ReadRequest {
                name,
                range: Some(*lines),
            });
        }
        let Run { result, notices } = read::read_many(&mut listing, &requests, context);
        for notice in notices {
            if notice.level() == Level::Warning {
                output.event(&notice)?;
            }
        }
        let results = result?;
        if args.json {
            let dump_options = DumpOptions {
                indent: Some(2),
                ensure_ascii: false,
                ..DumpOptions::default()
            };
            output.data(&json::dumps(&batch_document(&results), dump_options))?;
        } else {
            let rendered = render_batch_text(&results);
            for part in parts(&rendered) {
                context.check_interrupt()?;
                output.data_text(part)?;
            }
        }
        return Ok(CommandOutcome::Success);
    }

    let name = args.names.first().map_or("", String::as_str);
    let Run { result, notices } = read::read(&mut listing, name, slice, context);
    for notice in notices {
        if notice.level() == Level::Warning {
            output.event(&notice)?;
        }
    }
    for part in parts(&result?) {
        context.check_interrupt()?;
        output.data_text(part)?;
    }
    Ok(CommandOutcome::Success)
}

/// Parses repeated two-value `--range PATH FIRST:LAST` pairs into validated
/// `(path, SourceLines)` entries.
fn parse_range_args(raw: &[String]) -> Result<Vec<(&str, SourceLines)>, CommandError> {
    let mut out = Vec::with_capacity(raw.len() / 2);
    for pair in raw.as_chunks::<2>().0 {
        let path = pair[0].as_str();
        let spec = pair[1].as_str();
        let Some((left, right)) = spec.split_once(':') else {
            return Err(CommandError::InvalidOptionValue {
                option: "--range",
                reason: format!("invalid range {spec:?} (expected FIRST:LAST, 1-based inclusive)"),
            });
        };
        let first = left
            .parse::<usize>()
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| CommandError::InvalidOptionValue {
                option: "--range",
                reason: format!("range start in {spec:?} must be a positive integer"),
            })?;
        let last = right
            .parse::<usize>()
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| CommandError::InvalidOptionValue {
                option: "--range",
                reason: format!("range end in {spec:?} must be a positive integer"),
            })?;
        if last < first {
            return Err(CommandError::InvalidOptionValue {
                option: "--range",
                reason: format!("range end in {spec:?} must be >= range start"),
            });
        }
        out.push((path, SourceLines { first, last }));
    }
    Ok(out)
}

/// Builds the JSON document for batched `wiki read --json`.
fn batch_document(results: &[ReadResult]) -> Value {
    let entries = results
        .iter()
        .map(|entry| {
            let mut fields = vec![("path".to_owned(), Value::Str(entry.path.clone()))];
            if let Some(start) = entry.line_start {
                fields.push(("line_start".to_owned(), Value::Int(Int::from(start))));
            }
            if let Some(end) = entry.line_end {
                fields.push(("line_end".to_owned(), Value::Int(Int::from(end))));
            }
            fields.push(("text".to_owned(), Value::Str(entry.text.clone())));
            Value::Dict(fields)
        })
        .collect();
    Value::Dict(vec![
        ("results".to_owned(), Value::List(entries)),
        (
            "summary".to_owned(),
            Value::Dict(vec![(
                "results".to_owned(),
                Value::Int(Int::from(results.len())),
            )]),
        ),
    ])
}

/// Renders batched `wiki read` output as clearly delimited plain text.
fn render_batch_text(results: &[ReadResult]) -> String {
    let mut out = String::new();
    for (index, entry) in results.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        if let (Some(start), Some(end)) = (entry.line_start, entry.line_end) {
            let _ = writeln!(out, "==> {}:{}-{} <==", entry.path, start, end);
        } else {
            let _ = writeln!(out, "==> {} <==", entry.path);
        }
        out.push_str(&entry.text);
        if !entry.text.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

/// Returns `text` in parts of at most [`PART`] bytes, each cut on a
/// character's boundary.
fn parts(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let (part, after) = rest.split_at(rest.floor_char_boundary(PART));
        rest = after;
        Some(part)
    })
}

/// Returns the slice the options name, or `None` where none is given.
///
/// # Errors
///
/// Returns [`CommandError::ExclusiveOptions`] for two options given
/// together, and [`CommandError::InvalidSlice`] for a value that is not a
/// slice, an empty one among them.
fn slice(args: &ReadArgs) -> Result<Option<Slice>, CommandError> {
    let options = [
        ("--lines", Unit::Lines, &args.lines),
        ("--words", Unit::Words, &args.words),
        ("--chars", Unit::Chars, &args.chars),
    ];
    for (index, (first, _, given)) in options.iter().enumerate() {
        for (second, _, other) in &options[index + 1..] {
            if given.is_some() && other.is_some() {
                return Err(CommandError::ExclusiveOptions { first, second });
            }
        }
    }
    options
        .into_iter()
        .find_map(|(_, unit, given)| Some((unit, given.as_deref()?)))
        .map(|(unit, value)| parse_slice(unit, value))
        .transpose()
}

/// Reads `value` as a slice of `unit`, as v1's `parse_slice` does: two
/// numbers on either side of the first `:`, each of which may be left out.
///
/// # Errors
///
/// Returns [`CommandError::InvalidSlice`] for a value with no `:`, or with a
/// side that is not a number.
fn parse_slice(unit: Unit, value: &OsStr) -> Result<Slice, CommandError> {
    let invalid = || CommandError::InvalidSlice {
        value: value.to_owned(),
    };
    let bytes = value.as_bytes();
    let colon = bytes
        .iter()
        .position(|&byte| byte == b':')
        .ok_or_else(invalid)?;
    let (left, right) = (&bytes[..colon], &bytes[colon + 1..]);
    let bound = |side: &[u8]| -> Result<Option<i64>, CommandError> {
        if side.is_empty() {
            return Ok(None);
        }
        parse_int(side).map(Some).ok_or_else(invalid)
    };
    Ok(Slice {
        unit,
        start: bound(left)?,
        stop: bound(right)?,
    })
}

/// Reads `value` as v1's `parse_int` reads a number: an optional sign and
/// ASCII digits, which must fit a signed 64-bit integer. `None` for any
/// other value.
fn parse_int(value: &[u8]) -> Option<i64> {
    // A byte that is not UTF-8 is no character of the form.
    let text = str::from_utf8(value).ok()?;
    let matched = INTEGER.fullmatch(text)?;
    let (sign, digits) = (matched.get(1)?, matched.get(2)?);
    // A run past the digit count is out of range whatever it holds.
    if digits.len() > INT64_DIGITS {
        return None;
    }
    format!("{sign}{digits}").parse().ok()
}
