//! The `match` command for regex searches over page bodies or frontmatter.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::num::NonZeroUsize;
use std::os::unix::ffi::OsStrExt as _;
use std::str;

use clap::Args;
use clap::ValueEnum;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::matching;
use wiki_core::matching::MatchError;
use wiki_core::matching::MatchMode;
use wiki_core::matching::MatchOptions;
use wiki_core::matching::MatchSort;
use wiki_core::root::Inside;
use wiki_core::walk::Listing;
use wiki_pytext::re;
use wiki_pytext::re::Hint;
use wiki_pytext::text;

use crate::app::args::time_filter;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::app::root::RootArgs;
use crate::config::Config;

mod render;

/// Sort order flag values for `wiki match --sort`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum SortArg {
    /// Preserve walk order (default).
    Walk,
    /// Order by event date descending, undated last.
    Recent,
}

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
    #[arg(help = "Regex pattern to match")]
    pattern: String,
    #[arg(help = "Restrict scope to named subtree (relative path)")]
    name: Option<String>,
    #[command(flatten)]
    root: RootArgs,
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
    #[arg(
        short = 'C',
        long,
        value_name = "INTEGER",
        help = "Show N lines of leading and trailing context around each match (implies --lines)"
    )]
    context: Option<usize>,
    #[arg(
        short = 'B',
        long,
        value_name = "INTEGER",
        help = "Show N lines of leading context before each match (implies --lines)"
    )]
    before_context: Option<usize>,
    #[arg(
        short = 'A',
        long,
        value_name = "INTEGER",
        help = "Show N lines of trailing context after each match (implies --lines)"
    )]
    after_context: Option<usize>,
    #[arg(
        short = 'm',
        long,
        value_name = "INTEGER",
        help = "Show up to N matches per file (implies --lines unless --lineno is set)"
    )]
    max_count: Option<NonZeroUsize>,
    #[arg(
        long,
        help = "Show the enclosing Markdown heading per group (ignored with --lineno)"
    )]
    with_heading: bool,
    #[arg(
        long,
        help = "Show the page date and title per group (ignored with --lineno)"
    )]
    show_meta: bool,
    #[arg(
        long,
        value_enum,
        help = "Order match groups by walk order or event recency"
    )]
    sort: Option<SortArg>,
    #[arg(
        long,
        value_name = "DATE",
        help = "Include matches on or after this ISO-8601 date or timestamp"
    )]
    after: Option<String>,
    #[arg(
        long,
        value_name = "DATE",
        help = "Include matches strictly before this ISO-8601 date or timestamp"
    )]
    before: Option<String>,
    #[arg(
        long,
        value_name = "INTEGER",
        help = "Maximum serialized output size in bytes (at least 1)"
    )]
    max_bytes: Option<NonZeroUsize>,
    #[arg(
        long,
        help = "Ignore redundant standalone (?i) flags with -i/--ignore-case"
    )]
    normalize_flags: bool,
}

impl MatchArgs {
    /// Context and metadata imply full lines. A date filter or byte limit
    /// alone still lists each matching path once.
    fn show_lines(&self) -> bool {
        self.lines
            || self.context.is_some()
            || self.before_context.is_some()
            || self.after_context.is_some()
            || self.max_count.is_some()
            || self.with_heading
            || self.show_meta
    }

    /// Checks output conflicts before date filters and wiki discovery.
    fn options(&self) -> Result<MatchOptions, CommandError> {
        if self.lineno {
            if self.lines {
                return Err(CommandError::ExclusiveOptions {
                    first: "--lines",
                    second: "--lineno",
                });
            }
            for (option, value) in [
                ("--context", self.context),
                ("--before-context", self.before_context),
                ("--after-context", self.after_context),
            ] {
                if value.is_some() {
                    return Err(CommandError::ExclusiveOptions {
                        first: "--lineno",
                        second: option,
                    });
                }
            }
        }
        Ok(MatchOptions {
            before: self.before_context.or(self.context).unwrap_or_default(),
            after: self.after_context.or(self.context).unwrap_or_default(),
            max_count: self.max_count,
            with_heading: self.with_heading && !self.lineno,
            show_meta: self.show_meta && !self.lineno,
            sort: match self.sort.unwrap_or(SortArg::Walk) {
                SortArg::Walk => MatchSort::Walk,
                SortArg::Recent => MatchSort::Recent,
            },
            time: time_filter(self.after.as_deref(), self.before.as_deref())?,
        })
    }

    /// Normalization preserves character offsets, so errors can show the input.
    fn restore_pattern(&self, mut error: MatchError) -> MatchError {
        if let MatchError::Invalid { pattern, .. }
        | MatchError::Unsupported { pattern, .. }
        | MatchError::Search { pattern, .. } = &mut error
        {
            pattern.clone_from(&self.pattern);
        }
        error
    }
}

/// Matches the requested fields or body and reports a miss even in quiet mode.
pub(crate) fn run(
    output: &mut Output,
    args: &MatchArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    let path = args.root.checked_path()?;
    let options = args.options()?;
    let resolved = root::resolve(output, config, path, Inside::Resolve, context)?;
    let pattern = if args.normalize_flags && args.ignore_case {
        re::normalize_inline_ignore_case(&args.pattern)
    } else {
        Cow::Borrowed(args.pattern.as_str())
    };
    let hints = re::hints(&pattern).map_err(MatchError::Digits)?;
    let settings = config.settings(resolved.root);
    let compiled = matching::compile(&settings, &pattern, args.ignore_case);
    // Hints precede syntax and settings errors. An unsupported pattern gets
    // only the engine's refusal.
    if !matches!(compiled, Err(MatchError::Unsupported { .. })) {
        for hint in hints {
            output.hint(hint_line(hint))?;
        }
    }
    let search = compiled.map_err(|error| args.restore_pattern(error))?;
    // Keep the simple scans for ordinary output, even with a byte limit.
    let mode = if options != MatchOptions::default() {
        MatchMode::Context(options, settings.timestamp().map_err(MatchError::Settings)?)
    } else if args.lineno {
        MatchMode::LineNumbers
    } else if args.show_lines() {
        MatchMode::Lines
    } else {
        MatchMode::Paths
    };
    let fields = args.field.as_deref().map(fields);
    let mut listing = Listing::from_settings(&settings, &config.git);
    let name = args.name.as_deref().unwrap_or_default();
    let Run { result, notices } = matching::match_mode(
        &mut listing,
        &search,
        name,
        fields.as_deref(),
        args.all,
        mode,
        context,
    );
    output.warnings(&notices)?;
    let matched = result.map_err(|error| args.restore_pattern(error))?;
    if matched.is_empty() {
        output.notice("No matches found.")?;
        return Ok(CommandOutcome::Negative);
    }
    render::matches(output, args, &matched, context)?;
    Ok(CommandOutcome::Success)
}

/// Returns the diagnostic shared by `match` and the regex probe.
pub(super) fn hint_line(hint: Hint) -> &'static str {
    match hint {
        Hint::NestedSet => {
            "An unescaped '[[' opens a character class; match a wikilink with '\\[\\['."
        }
        Hint::SetOperation => {
            "A doubled '--', '&&', '~~' or '||' inside a character class is not a \
                set operation; escape each character to match it as written."
        }
    }
}

/// Keeps empty keys and skips undecodable ones. An explicit field list always
/// searches frontmatter, even when no key can match.
fn fields(field: &OsStr) -> Vec<String> {
    field
        .as_bytes()
        .split(|&byte| byte == b',')
        .filter_map(|part| str::from_utf8(part).ok())
        .map(|part| text::strip(part).to_owned())
        .collect()
}
