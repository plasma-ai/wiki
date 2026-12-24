//! The `read` command, with v1's reading of its slice options (`parse_int`
//! and `parse_slice`).

use std::ffi::OsStr;
use std::ffi::OsString;
use std::iter;
use std::num::NonZeroUsize;
use std::os::unix::ffi::OsStrExt as _;
use std::str;
use std::sync::LazyLock;

use clap::ArgAction;
use clap::Args;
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
use crate::app::root::RootArgs;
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
    about = "Read wiki entries or excerpts",
    long_about = "Read wiki entries or excerpts\n\n\
        A single NAME prints the content verbatim with no appended newline, so \
        redirected output round-trips byte-for-byte for LF files (reads normalize \
        CRLF). A body slice keeps the frontmatter and appends a trailing newline.\n\n\
        Use --batch for several names or --range for physical lines including \
        frontmatter. Whole entries come first, then ranges in request order. \
        Each has a header unless you select --json."
)]
pub(crate) struct ReadArgs {
    // The name is taken as UTF-8, as the resolution reads it, so a name
    // that is not is a usage error where v1 resolves it.
    #[arg(
        required_unless_present_any = ["batch", "range"],
        help = "File or directory path to read (relative to wiki root)"
    )]
    name: Option<String>,
    #[command(flatten)]
    root: RootArgs,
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
        num_args = 1..,
        value_name = "NAME",
        conflicts_with_all = ["name", "lines", "words", "chars"],
        help = "Read one or more entries in order, with a header before each"
    )]
    batch: Vec<String>,
    #[arg(
        long,
        action = ArgAction::Append,
        num_args = 2,
        conflicts_with_all = ["lines", "words", "chars"],
        value_names = ["PATH", "FIRST:LAST"],
        help = "Read a 1-based inclusive physical line range from PATH (repeatable)"
    )]
    range: Vec<String>,
    #[arg(
        long,
        conflicts_with_all = ["lines", "words", "chars"],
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
    let path = args.root.checked_path()?;
    let slice = slice(args)?;
    let ranges = parse_ranges(&args.range)?;
    let resolved = root::resolve(output, config, path, Inside::Resolve, context)?;
    let settings = Settings::new(resolved.root.clone(), config.tzpath.clone());
    let mut listing = Listing::new(
        resolved.root,
        PatternSource::Settings(&settings),
        &config.git,
    );
    if let Some(name) = &args.name
        && ranges.is_empty()
        && !args.json
    {
        let Run { result, notices } = read::read(&mut listing, name, slice, context);
        for notice in notices {
            if notice.level() == Level::Warning {
                output.event(&notice)?;
            }
        }
        write_text(output, &result?, context)?;
        return Ok(CommandOutcome::Success);
    }

    let requests: Vec<_> = args
        .name
        .iter()
        .chain(&args.batch)
        .map(|name| ReadRequest { name, range: None })
        .chain(ranges)
        .collect();
    let Run { result, notices } = read::read_many(&mut listing, &requests, context);
    for notice in notices {
        if notice.level() == Level::Warning {
            output.event(&notice)?;
        }
    }
    let results = result?;
    if args.json {
        let options = DumpOptions {
            indent: Some(2),
            ensure_ascii: false,
            ..DumpOptions::default()
        };
        let document = json::dumps(&batch_document(results), options);
        write_text(output, &document, context)?;
        output.data("")?;
    } else {
        for (index, entry) in results.iter().enumerate() {
            if index > 0 {
                output.data("")?;
            }
            match &entry.lines {
                Some(lines) => output.data(&format!(
                    "==> {}:{}-{} <==",
                    entry.path,
                    lines.start(),
                    lines.end()
                ))?,
                None => output.data(&format!("==> {} <==", entry.path))?,
            }
            write_text(output, &entry.text, context)?;
            // Ranges contain separators only. A trailing separator starts a blank line.
            if entry.lines.is_some() || !entry.text.ends_with('\n') {
                output.data("")?;
            }
        }
    }
    Ok(CommandOutcome::Success)
}

/// Parses each two-value `--range PATH FIRST:LAST` before the first read.
fn parse_ranges(raw: &[String]) -> Result<Vec<ReadRequest<'_>>, CommandError> {
    raw.as_chunks::<2>()
        .0
        .iter()
        .map(|[name, spec]| {
            let invalid = || CommandError::InvalidOptionValue {
                option: "--range",
                reason: format!("expects FIRST:LAST with 1 <= FIRST <= LAST, got {spec:?}"),
            };
            let (first, last) = spec.split_once(':').ok_or_else(invalid)?;
            let first = first.parse::<NonZeroUsize>().ok().ok_or_else(invalid)?;
            let last = last.parse::<NonZeroUsize>().ok().ok_or_else(invalid)?;
            if last < first {
                return Err(invalid());
            }
            Ok(ReadRequest {
                name,
                range: Some(SourceLines { first, last }),
            })
        })
        .collect()
}

/// Builds the JSON document for `wiki read --json`.
fn batch_document(results: Vec<ReadResult>) -> Value {
    let count = results.len();
    let entries = results
        .into_iter()
        .map(|entry| {
            let mut fields = vec![("path".to_owned(), Value::Str(entry.path))];
            if let Some(lines) = entry.lines {
                fields.push((
                    "line_start".to_owned(),
                    Value::Int(Int::from(*lines.start())),
                ));
                fields.push(("line_end".to_owned(), Value::Int(Int::from(*lines.end()))));
            }
            fields.push(("text".to_owned(), Value::Str(entry.text)));
            Value::Dict(fields)
        })
        .collect();
    Value::Dict(vec![
        ("results".to_owned(), Value::List(entries)),
        (
            "summary".to_owned(),
            Value::Dict(vec![("results".to_owned(), Value::Int(Int::from(count)))]),
        ),
    ])
}

/// Writes a result in parts so an interrupt stops a large read promptly.
fn write_text(output: &mut Output, text: &str, context: Context<'_>) -> Result<(), CommandError> {
    for part in parts(text) {
        context.check_interrupt()?;
        output.data_text(part)?;
    }
    Ok(())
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
