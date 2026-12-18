//! The `match` command, with the hint lines v1 prints for a risky pattern
//! (`pattern_hints`).

use std::ffi::OsStr;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;
use std::str;

use clap::Args;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::matching;
use wiki_core::matching::FileMatch;
use wiki_core::matching::MatchError;
use wiki_core::matching::MatchMode;
use wiki_core::notice::Level;
use wiki_core::root::Inside;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_pytext::re;
use wiki_pytext::re::Hint;
use wiki_pytext::text;

use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::config::Config;

/// The line v1 prints for a pattern with an unescaped `[[`.
const NESTED_SET: &str =
    "An unescaped '[[' opens a character class; match a wikilink with '\\[\\['.";

/// The line v1 prints for a pattern with a doubled set operator inside a
/// character class.
const SET_OPERATION: &str = "A doubled '--', '&&', '~~' or '||' inside a character class is not a \
    set operation; escape each character to match it as written.";

/// The arguments of `match`.
#[derive(Debug, Args)]
#[command(
    about = "Match wiki content lines against a regex pattern",
    long_about = "Match wiki content lines against a regex pattern\n\n\
        Follows the grep convention: a match exits 0, no match prints a notice on \
        stderr and exits 1, and an error (invalid regex, no resolvable wiki) exits \
        2, so scripts should branch on the exit code rather than parse the output."
)]
pub(crate) struct MatchArgs {
    // The pattern and the name are taken as UTF-8, as the gateway and the
    // resolution read them, so one that is not is a usage error where v1
    // runs it (D16).
    #[arg(help = "Regex pattern to match")]
    pattern: String,
    #[arg(help = "Restrict scope to named subtree (relative path)")]
    name: Option<String>,
    // An empty value is taken, so the command refuses it in v1's words.
    #[arg(
        long,
        value_parser = OsStringValueParser::new().map(PathBuf::from),
        help = "Wiki root directory. Defaults to the enclosing wiki root (the \
            ancestor declaring .wiki/settings.json, else the outermost _index.md \
            chain), else {cwd}/wiki/"
    )]
    path: Option<PathBuf>,
    #[arg(short, long, help = "Comma-separated frontmatter fields to match")]
    field: Option<OsString>,
    #[arg(short, long, help = "Case-insensitive matching")]
    ignore_case: bool,
    #[arg(short, long, help = "Include non-markdown files in the match")]
    all: bool,
    #[arg(long, help = "Show matching lines with line numbers")]
    lines: bool,
    #[arg(long, help = "Show file paths with line numbers (no content)")]
    lineno: bool,
}

/// Runs the `match` command: prints each file that holds a line the
/// pattern finds, or with `--lines` or `--lineno` each such line, as v1
/// does; no line found is the answer no.
///
/// The options are checked in v1's order, before the wiki is found: an empty
/// `--path`, then `--lines` given with `--lineno`. Once the wiki is found,
/// a hint line for each risky construct of the pattern prints on stderr,
/// before the pattern is refused or run; a number in it too long for `int`
/// is the error in their place, as in v1. A pattern the engine does not run
/// prints no hint line: its refusal stands for v1's lines (D3). A notice of
/// a warning's level prints on stderr as v1's logging prints it where no
/// handler is set.
pub(crate) fn run(
    output: &mut Output,
    args: &MatchArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    root::refuse_empty_path(args.path.as_deref())?;
    if args.lines && args.lineno {
        return Err(CommandError::ExclusiveOptions {
            first: "--lines",
            second: "--lineno",
        });
    }
    let resolved = root::resolve(
        output,
        config,
        args.path.as_deref(),
        Inside::Resolve,
        context,
    )?;
    let hints = re::hints(&args.pattern).map_err(MatchError::Digits)?;
    let settings = Settings::new(resolved.root.clone(), config.tzpath.clone());
    let compiled = matching::compile(&settings, &args.pattern, args.ignore_case);
    if !matches!(compiled, Err(MatchError::Unsupported { .. })) {
        for hint in hints {
            output.hint(match hint {
                Hint::NestedSet => NESTED_SET,
                Hint::SetOperation => SET_OPERATION,
            })?;
        }
    }
    let search = compiled?;
    let fields = args.field.as_deref().map(fields);
    let mut listing = Listing::new(
        resolved.root,
        PatternSource::Settings(&settings),
        &config.git,
    );
    let name = args.name.as_deref().unwrap_or_default();
    let mode = if args.lines {
        MatchMode::Lines
    } else if args.lineno {
        MatchMode::LineNumbers
    } else {
        MatchMode::Paths
    };
    let Run { result, notices } = matching::match_mode(
        &mut listing,
        &search,
        name,
        fields.as_deref(),
        args.all,
        mode,
        context,
    );
    for notice in notices {
        if notice.level() == Level::Warning {
            output.event(&notice)?;
        }
    }
    let matched = result?;
    // grep's convention: no match is the answer no, told on stderr.
    if matched.is_empty() {
        output.notice("No matches found.")?;
        return Ok(CommandOutcome::Negative);
    }
    for file in &matched {
        match file {
            FileMatch::Path(path) => {
                context.check_interrupt()?;
                output.data(path.as_str())?;
            }
            FileMatch::LineNumbers { path, lines } => {
                for &line_number in lines {
                    context.check_interrupt()?;
                    output.data(&format!("{path}:{line_number}"))?;
                }
            }
            FileMatch::Lines { path, lines } => {
                for (line_number, line) in lines {
                    context.check_interrupt()?;
                    output.data(&format!("{path}:{line_number}: {line}"))?;
                }
            }
        }
    }
    Ok(CommandOutcome::Success)
}

/// Returns the frontmatter keys `--field` names, as v1 reads them: the
/// parts of the value between its commas, each stripped of white space,
/// an empty one among them.
///
/// A part that is not UTF-8 names no key a block holds, so it is left out,
/// and the value still asks for the fields in place of the body.
fn fields(field: &OsStr) -> Vec<String> {
    field
        .as_bytes()
        .split(|&byte| byte == b',')
        .filter_map(|part| str::from_utf8(part).ok())
        .map(|part| text::strip(part).to_owned())
        .collect()
}
