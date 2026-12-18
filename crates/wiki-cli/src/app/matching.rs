//! The `match` command, with the hint lines v1 prints for a risky pattern
//! (`pattern_hints`), plus opt-in contextual windows, enclosing headings,
//! metadata, sorting, and output byte budgets.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;
use std::str;

use clap::Args;
use clap::ValueEnum;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::matching;
use wiki_core::matching::FileMatch;
use wiki_core::matching::MatchError;
use wiki_core::matching::MatchGroup;
use wiki_core::matching::MatchMode;
use wiki_core::matching::MatchOptions;
use wiki_core::matching::MatchSort;
use wiki_core::notice::Level;
use wiki_core::root::Inside;
use wiki_core::settings::Settings;
use wiki_core::temporal::TimeFilter;
use wiki_core::temporal::parse_bound;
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
#[expect(
    clippy::struct_excessive_bools,
    reason = "CLI flag struct maps directly to user-facing command-line flags"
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
    #[arg(
        short = 'C',
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Show N lines of leading and trailing context around each match (implies --lines)"
    )]
    context: Option<i64>,
    #[arg(
        short = 'B',
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Show N lines of leading context before each match (implies --lines)"
    )]
    before_context: Option<i64>,
    #[arg(
        short = 'A',
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Show N lines of trailing context after each match (implies --lines)"
    )]
    after_context: Option<i64>,
    #[arg(
        short = 'm',
        long,
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Stop after N matching lines per file (at least 1)"
    )]
    max_count: Option<i64>,
    #[arg(
        long,
        help = "Show the nearest enclosing Markdown heading for each match group"
    )]
    with_heading: bool,
    #[arg(long, help = "Show page date and title once per match group")]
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
        allow_negative_numbers = true,
        value_name = "INTEGER",
        help = "Maximum serialized output size in bytes (at least 1)"
    )]
    max_bytes: Option<i64>,
    #[arg(
        long,
        help = "Strip redundant standalone (?i) inline flags when -i/--ignore-case is set"
    )]
    normalize_flags: bool,
}

/// Runs the `match` command: prints each file that holds a line the
/// pattern finds, or with `--lines` or `--lineno` each such line, as v1
/// does; no line found is the answer no.
///
/// The options are checked in v1's order, before the wiki is found: an empty
/// `--path`, then `--lines` given with `--lineno`, then opt-in context and
/// budget bounds. Once the wiki is found, a hint line for each risky construct
/// of the pattern prints on stderr, before the pattern is refused or run; a
/// number in it too long for `int` is the error in their place, as in v1.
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
    if args.lineno {
        if args.context.is_some() {
            return Err(CommandError::ExclusiveOptions {
                first: "--lineno",
                second: "--context",
            });
        }
        if args.before_context.is_some() {
            return Err(CommandError::ExclusiveOptions {
                first: "--lineno",
                second: "--before-context",
            });
        }
        if args.after_context.is_some() {
            return Err(CommandError::ExclusiveOptions {
                first: "--lineno",
                second: "--after-context",
            });
        }
    }

    let base_context = parse_nonneg_usize(args.context, "--context")?;
    let before = parse_nonneg_usize(args.before_context, "--before-context")?
        .or(base_context)
        .unwrap_or(0);
    let after = parse_nonneg_usize(args.after_context, "--after-context")?
        .or(base_context)
        .unwrap_or(0);
    let max_count = parse_positive_usize(args.max_count, "--max-count")?;
    let max_bytes = parse_positive_usize(args.max_bytes, "--max-bytes")?;
    let after_ts = args.after.as_deref().map(parse_bound).transpose()?;
    let before_ts = args.before.as_deref().map(parse_bound).transpose()?;

    let resolved = root::resolve(
        output,
        config,
        args.path.as_deref(),
        Inside::Resolve,
        context,
    )?;
    let effective_pattern: Cow<'_, str> = if args.normalize_flags && args.ignore_case {
        Cow::Owned(matching::normalize_inline_ignore_case(&args.pattern))
    } else {
        Cow::Borrowed(&args.pattern)
    };
    let hints = re::hints(&effective_pattern).map_err(MatchError::Digits)?;
    let settings = Settings::new(resolved.root.clone(), config.tzpath.clone());
    let compiled = matching::compile(&settings, &effective_pattern, args.ignore_case);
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

    let contextual = args.context.is_some()
        || args.before_context.is_some()
        || args.after_context.is_some()
        || max_count.is_some()
        || args.with_heading
        || args.show_meta
        || args.sort.is_some()
        || after_ts.is_some()
        || before_ts.is_some()
        || max_bytes.is_some();

    if contextual {
        let options = MatchOptions {
            before,
            after,
            max_count,
            with_heading: args.with_heading,
            show_meta: args.show_meta,
            sort: match args.sort.unwrap_or(SortArg::Walk) {
                SortArg::Walk => MatchSort::Walk,
                SortArg::Recent => MatchSort::Recent,
            },
            time: TimeFilter {
                after: after_ts,
                before: before_ts,
            },
        };
        let Run { result, notices } = matching::match_context(
            &mut listing,
            &search,
            name,
            fields.as_deref(),
            args.all,
            &options,
            context,
        );
        for notice in notices {
            if notice.level() == Level::Warning {
                output.event(&notice)?;
            }
        }
        let groups = result?;
        if groups.is_empty() {
            output.notice("No matches found.")?;
            return Ok(CommandOutcome::Negative);
        }
        let show_lines = args.lines
            || args.context.is_some()
            || args.before_context.is_some()
            || args.after_context.is_some()
            || args.with_heading
            || args.show_meta
            || max_count.is_some();
        let (rendered, truncated) = render_groups(
            &groups,
            show_lines,
            args.lineno,
            args.with_heading,
            args.show_meta,
            max_bytes.map(NonZeroUsize::get),
            context,
        )?;
        if !rendered.is_empty() {
            output.data_text(&rendered)?;
        }
        if truncated && let Some(budget) = max_bytes {
            output.notice(&format!("Output truncated at {} bytes.", budget.get()))?;
        }
        return Ok(CommandOutcome::Success);
    }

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

/// Renders contextual match groups, enforcing an optional byte budget cleanly
/// at group/line boundaries.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "formatter mirrors explicit CLI display flags"
)]
fn render_groups(
    groups: &[MatchGroup],
    show_lines: bool,
    lineno: bool,
    with_heading: bool,
    show_meta: bool,
    max_bytes: Option<usize>,
    context: Context<'_>,
) -> Result<(String, bool), CommandError> {
    let mut out = String::new();
    let mut truncated = false;
    let rich_blocks = with_heading || show_meta;

    if !show_lines && !lineno {
        let mut seen_paths = std::collections::BTreeSet::new();
        for group in groups {
            context.check_interrupt()?;
            if !seen_paths.insert(group.path.as_str()) {
                continue;
            }
            let entry = format!("{}\n", group.path);
            if let Some(budget) = max_bytes
                && out.len() + entry.len() > budget
            {
                truncated = true;
                break;
            }
            out.push_str(&entry);
        }
        return Ok((out, truncated));
    }

    if lineno {
        for group in groups {
            for line in &group.lines {
                if !line.matched {
                    continue;
                }
                context.check_interrupt()?;
                let entry = format!("{}:{}\n", group.path, line.number);
                if let Some(budget) = max_bytes
                    && out.len() + entry.len() > budget
                {
                    truncated = true;
                    return Ok((out, truncated));
                }
                out.push_str(&entry);
            }
        }
        return Ok((out, truncated));
    }

    for (index, group) in groups.iter().enumerate() {
        context.check_interrupt()?;
        let mut chunk = String::new();
        if rich_blocks {
            if index > 0 {
                chunk.push('\n');
            }
            let _ = write!(chunk, "{}", group.path);
            if show_meta {
                if let Some(date) = group
                    .event_date
                    .as_deref()
                    .or_else(|| group.meta.as_ref().and_then(|m| m.event_date.as_deref()))
                {
                    let _ = write!(chunk, "  {date}");
                }
                if let Some(meta) = &group.meta
                    && !meta.title.is_empty()
                {
                    let _ = write!(chunk, "  {}", meta.title);
                }
            }
            chunk.push('\n');
            if with_heading && let Some(heading) = &group.heading {
                if let Some(h_line) = group.heading_line {
                    let _ = writeln!(chunk, "{h_line}  {heading}");
                } else {
                    let _ = writeln!(chunk, "{heading}");
                }
            }
            for line in &group.lines {
                let sep = if line.matched { ':' } else { '-' };
                if line.text.is_empty() {
                    let _ = writeln!(chunk, "{}{sep}", line.number);
                } else {
                    let _ = writeln!(chunk, "{}{sep} {}", line.number, line.text);
                }
            }
        } else {
            if index > 0 {
                chunk.push_str("--\n");
            }
            for line in &group.lines {
                if line.matched {
                    let _ = writeln!(chunk, "{}:{}: {}", group.path, line.number, line.text);
                } else {
                    let _ = writeln!(chunk, "{}-{}- {}", group.path, line.number, line.text);
                }
            }
        }
        if let Some(budget) = max_bytes
            && out.len() + chunk.len() > budget
        {
            truncated = true;
            break;
        }
        out.push_str(&chunk);
    }

    Ok((out, truncated))
}

/// Validates an optional non-negative `i64` option as `usize`.
fn parse_nonneg_usize(
    value: Option<i64>,
    option: &'static str,
) -> Result<Option<usize>, CommandError> {
    match value {
        None => Ok(None),
        Some(raw) => Ok(Some(
            usize::try_from(raw)
                .ok()
                .ok_or(CommandError::BelowBound { option, bound: 0 })?,
        )),
    }
}

/// Validates an optional positive `i64` option as `NonZeroUsize`.
fn parse_positive_usize(
    value: Option<i64>,
    option: &'static str,
) -> Result<Option<NonZeroUsize>, CommandError> {
    match value {
        None => Ok(None),
        Some(raw) => Ok(Some(
            usize::try_from(raw)
                .ok()
                .and_then(NonZeroUsize::new)
                .ok_or(CommandError::BelowBound { option, bound: 1 })?,
        )),
    }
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
