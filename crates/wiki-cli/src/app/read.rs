//! The `read` command, with v1's reading of its slice options (`parse_int`
//! and `parse_slice`).

use std::ffi::OsStr;
use std::ffi::OsString;
use std::iter;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;
use std::str;
use std::sync::LazyLock;

use clap::Args;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::notice::Level;
use wiki_core::read;
use wiki_core::read::Slice;
use wiki_core::read::Unit;
use wiki_core::root::Inside;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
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
    about = "Return content for a named wiki entry.",
    long_about = "Return content for a named wiki entry.\n\n\
        Prints the content verbatim with no appended newline, so redirected \
        output round-trips byte-for-byte for LF files (reads normalize CRLF); a \
        slice keeps the frontmatter and appends a trailing newline."
)]
pub(crate) struct ReadArgs {
    // The name is taken as UTF-8, as the resolution reads it, so a name
    // that is not is a usage error where v1 resolves it (D16).
    #[arg(help = "File or directory path to read (relative to wiki root).")]
    name: String,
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
        short,
        long,
        allow_hyphen_values = true,
        help = "Slice the body by line range (0-indexed half-open; e.g. n:m, n:, :m)."
    )]
    lines: Option<OsString>,
    #[arg(
        short,
        long,
        allow_hyphen_values = true,
        help = "Slice the body by word range (0-indexed half-open; e.g. n:m, n:, :m)."
    )]
    words: Option<OsString>,
    #[arg(
        short,
        long,
        allow_hyphen_values = true,
        help = "Slice the body by character range (0-indexed half-open; e.g. n:m, n:, :m)."
    )]
    chars: Option<OsString>,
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
    let Run { result, notices } = read::read(&mut listing, &args.name, slice, context);
    for notice in notices {
        if notice.level() == Level::Warning {
            output.notice(&notice.description())?;
        }
    }
    for part in parts(&result?) {
        context.check_interrupt()?;
        output.data_text(part)?;
    }
    Ok(CommandOutcome::Success)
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
pub(crate) fn parse_int(value: &[u8]) -> Option<i64> {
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
