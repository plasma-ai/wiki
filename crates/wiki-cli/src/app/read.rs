//! The `read` command for whole entries, body slices and physical line ranges.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::num::NonZeroUsize;
use std::sync::LazyLock;

use clap::ArgAction;
use clap::Args;
use serde::Serialize;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::read;
use wiki_core::read::ReadRequest;
use wiki_core::read::ReadResult;
use wiki_core::read::Slice;
use wiki_core::read::SourceLines;
use wiki_core::read::Unit;
use wiki_core::root::Inside;
use wiki_core::walk::Listing;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::output::counted_list;
use crate::app::root;
use crate::app::root::RootArgs;
use crate::config::Config;

/// A slice bound. The captures separate the sign and significant digits.
pub(crate) static INTEGER: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new("([+-]?)0*([0-9]+)", Flags::default())
        .expect("the gateway should compile the integer")
});

/// Maximum bytes between interrupt checks while writing a large entry or report.
const WRITE_CHUNK_BYTES: usize = 64 * 1024;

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

/// Writes a single entry or body slice without adding a newline, or a complete batch.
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
    let settings = config.settings(resolved.root);
    let mut listing = Listing::from_settings(&settings, &config.git);
    if let Some(name) = &args.name
        && ranges.is_empty()
        && !args.json
    {
        let Run { result, notices } = read::read(&mut listing, name, slice, context);
        output.warnings(&notices)?;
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
    output.warnings(&notices)?;
    let results = result?;
    if args.json {
        let entries: Vec<_> = results.iter().map(Entry::from).collect();
        let document = counted_list("results", &entries);
        write_text(output, &document, context)?;
        output.data("")?;
    } else {
        write_batch(output, &results, context)?;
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
            let first = first.parse::<NonZeroUsize>().map_err(|_error| invalid())?;
            let last = last.parse::<NonZeroUsize>().map_err(|_error| invalid())?;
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

#[derive(Serialize)]
struct Entry<'a> {
    path: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    line_start: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line_end: Option<usize>,
    text: &'a str,
}

impl<'a> From<&'a ReadResult> for Entry<'a> {
    fn from(entry: &'a ReadResult) -> Self {
        let lines = entry.lines.as_ref();
        Self {
            path: &entry.path,
            line_start: lines.map(|lines| *lines.start()),
            line_end: lines.map(|lines| *lines.end()),
            text: &entry.text,
        }
    }
}

fn write_batch(
    output: &mut Output,
    results: &[ReadResult],
    context: Context<'_>,
) -> Result<(), CommandError> {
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
        // A final newline in a range starts a blank line that still needs its end.
        if entry.lines.is_some() || !entry.text.ends_with('\n') {
            output.data("")?;
        }
    }
    Ok(())
}

fn write_text(
    output: &mut Output,
    mut text: &str,
    context: Context<'_>,
) -> Result<(), CommandError> {
    while !text.is_empty() {
        let (chunk, rest) = text.split_at(text.floor_char_boundary(WRITE_CHUNK_BYTES));
        context.check_interrupt()?;
        output.data_text(chunk)?;
        text = rest;
    }
    Ok(())
}

/// Reports conflicts in flag order before validating either slice.
fn slice(args: &ReadArgs) -> Result<Option<Slice>, CommandError> {
    let mut given = [
        ("--lines", Unit::Lines, &args.lines),
        ("--words", Unit::Words, &args.words),
        ("--chars", Unit::Chars, &args.chars),
    ]
    .into_iter()
    .filter_map(|(name, unit, value)| Some((name, unit, value.as_deref()?)));
    let Some((first, unit, value)) = given.next() else {
        return Ok(None);
    };
    if let Some((second, ..)) = given.next() {
        return Err(CommandError::ExclusiveOptions { first, second });
    }
    parse_slice(unit, value).map(Some)
}

/// Parses a half-open body slice. Either or both bounds may be omitted.
fn parse_slice(unit: Unit, value: &OsStr) -> Result<Slice, CommandError> {
    let invalid = || CommandError::InvalidSlice {
        value: value.to_owned(),
    };
    let (start, stop) = value
        .to_str()
        .and_then(|text| text.split_once(':'))
        .ok_or_else(invalid)?;
    let bound = |text: &str| -> Result<Option<i64>, CommandError> {
        if text.is_empty() {
            return Ok(None);
        }
        INTEGER.fullmatch(text).ok_or_else(invalid)?;
        text.parse().map(Some).map_err(|_error| invalid())
    };
    Ok(Slice {
        unit,
        start: bound(start)?,
        stop: bound(stop)?,
    })
}
