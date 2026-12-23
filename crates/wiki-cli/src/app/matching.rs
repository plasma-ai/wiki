//! The `match` command, with the hint lines v1 prints for a risky pattern
//! (`pattern_hints`).

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::os::unix::ffi::OsStrExt as _;
use std::str;

use clap::Args;
use clap::ValueEnum;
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
use crate::app::root::RootArgs;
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
pub(crate) struct MatchArgs {
    // The pattern and the name are taken as UTF-8, as the gateway and the
    // resolution read them, so one that is not is a usage error where v1
    // runs it.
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
        help = "Show up to N matching lines per file (implies --lines)"
    )]
    max_count: Option<NonZeroUsize>,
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
        value_name = "INTEGER",
        help = "Maximum serialized output size in bytes (at least 1)"
    )]
    max_bytes: Option<NonZeroUsize>,
    #[arg(
        long,
        help = "Strip redundant standalone (?i) inline flags when -i/--ignore-case is set"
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

    /// Check contextual options before resolving the wiki.
    fn options(&self) -> Result<MatchOptions, CommandError> {
        if self.lineno {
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
            with_heading: self.with_heading,
            show_meta: self.show_meta,
            sort: match self.sort.unwrap_or(SortArg::Walk) {
                SortArg::Walk => MatchSort::Walk,
                SortArg::Recent => MatchSort::Recent,
            },
            time: TimeFilter {
                after: self.after.as_deref().map(parse_bound).transpose()?,
                before: self.before.as_deref().map(parse_bound).transpose()?,
            },
        })
    }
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
/// prints no hint line: its refusal stands for v1's lines. A notice of
/// a warning's level prints on stderr as v1's logging prints it where no
/// handler is set.
pub(crate) fn run(
    output: &mut Output,
    args: &MatchArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    let path = args.root.checked_path()?;
    if args.lines && args.lineno {
        return Err(CommandError::ExclusiveOptions {
            first: "--lines",
            second: "--lineno",
        });
    }
    let options = args.options()?;
    let resolved = root::resolve(output, config, path, Inside::Resolve, context)?;
    let pattern = if args.normalize_flags && args.ignore_case {
        Cow::Owned(normalize_inline_ignore_case(&args.pattern))
    } else {
        Cow::Borrowed(args.pattern.as_str())
    };
    let hints = re::hints(&pattern).map_err(MatchError::Digits)?;
    let settings = Settings::new(resolved.root.clone(), config.tzpath.clone());
    let compiled = matching::compile(&settings, &pattern, args.ignore_case);
    if !matches!(compiled, Err(MatchError::Unsupported { .. })) {
        for hint in hints {
            output.hint(hint_line(hint))?;
        }
    }
    let search = compiled?;
    // Keep the simple scans for ordinary output, even with a byte limit.
    let mode = if options != MatchOptions::default() {
        MatchMode::Context(options, settings.timestamp().map_err(MatchError::Settings)?)
    } else if args.show_lines() {
        MatchMode::Lines
    } else if args.lineno {
        MatchMode::LineNumbers
    } else {
        MatchMode::Paths
    };
    let fields = args.field.as_deref().map(fields);
    let mut listing = Listing::new(
        resolved.root,
        PatternSource::Settings(&settings),
        &config.git,
    );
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
    let budget = args.max_bytes.map_or(usize::MAX, NonZeroUsize::get);
    if !write_matches(output, &matched, args, budget, context)? {
        output.notice(&format!("Output truncated at {budget} bytes."))?;
    }
    Ok(CommandOutcome::Success)
}

/// Writes complete lines or groups, returning false if the next one would
/// exceed the byte budget. Each entry includes its final newline.
fn write_matches(
    output: &mut Output,
    files: &[FileMatch],
    args: &MatchArgs,
    mut remaining: usize,
    context: Context<'_>,
) -> Result<bool, CommandError> {
    let mut emit = |line: &str| -> Result<bool, CommandError> {
        context.check_interrupt()?;
        if line.len() > remaining {
            return Ok(false);
        }
        remaining -= line.len();
        output.data_text(line)?;
        Ok(true)
    };
    let show_lines = args.show_lines();
    let rich = args.with_heading || args.show_meta;
    let mut seen = BTreeSet::new();
    for (index, file) in files.iter().enumerate() {
        match file {
            FileMatch::Path(path) => {
                if !emit(&format!("{path}\n"))? {
                    return Ok(false);
                }
            }
            FileMatch::LineNumbers { path, lines } => {
                for number in lines {
                    if !emit(&format!("{path}:{number}\n"))? {
                        return Ok(false);
                    }
                }
            }
            FileMatch::Lines { path, lines } => {
                for (number, line) in lines {
                    if !emit(&format!("{path}:{number}: {line}\n"))? {
                        return Ok(false);
                    }
                }
            }
            FileMatch::Group(group) if args.lineno => {
                for line in &group.lines {
                    if line.matched && !emit(&format!("{}:{}\n", group.path, line.number))? {
                        return Ok(false);
                    }
                }
            }
            FileMatch::Group(group) if !show_lines => {
                let path = group.path.as_str();
                if seen.insert(path) && !emit(&format!("{path}\n"))? {
                    return Ok(false);
                }
            }
            FileMatch::Group(group) => {
                let text = render_group(group, rich, index > 0, context)?;
                if !emit(&text)? {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

/// Renders one group, including its separator.
fn render_group(
    group: &MatchGroup,
    rich: bool,
    separate: bool,
    context: Context<'_>,
) -> Result<String, CommandError> {
    let mut out = String::new();
    if rich {
        if separate {
            out.push('\n');
        }
        let _ = write!(out, "{}", group.path);
        if let Some(meta) = &group.meta {
            if let Some(date) = &group.event_date {
                let _ = write!(out, "  {date}");
            }
            if !meta.title.is_empty() {
                let _ = write!(out, "  {}", meta.title);
            }
        }
        out.push('\n');
        if let Some((number, heading)) = &group.heading
            && group
                .lines
                .first()
                .is_none_or(|line| line.number != *number)
        {
            let _ = writeln!(out, "{number}  {heading}");
        }
    } else if separate {
        out.push_str("--\n");
    }
    for line in &group.lines {
        context.check_interrupt()?;
        let separator = if line.matched { ':' } else { '-' };
        if !rich {
            let _ = write!(out, "{}{separator}", group.path);
        }
        let _ = write!(out, "{}{separator}", line.number);
        if !rich || !line.text.is_empty() {
            out.push(' ');
            out.push_str(&line.text);
        }
        out.push('\n');
    }
    Ok(out)
}

/// Strips redundant standalone `(?i)` flags outside character classes and
/// comments. Keep escaped characters, scoped flags and multi-flag blocks.
fn normalize_inline_ignore_case(pattern: &str) -> String {
    let mut chars = pattern.chars();
    let mut out = String::with_capacity(pattern.len());
    let mut in_class = false;
    let mut in_comment = false;
    while let Some(ch) = chars.next() {
        if ch == '(' && !in_class && !in_comment {
            if let Some(rest) = chars.as_str().strip_prefix("?i)") {
                chars = rest.chars();
                continue;
            }
            in_comment = chars.as_str().starts_with("?#");
        }
        out.push(ch);
        match ch {
            '\\' => out.extend(chars.next()),
            ')' => in_comment = false,
            '[' if !in_class && !in_comment => {
                in_class = true;
                // The first ] after [ or [^ is a literal.
                for prefix in ['^', ']'] {
                    if chars.as_str().starts_with(prefix) {
                        out.extend(chars.next());
                    }
                }
            }
            ']' => in_class = false,
            _ => {}
        }
    }
    out
}

/// Returns the line `wiki match` prints for `hint`, in v1's words.
pub(super) fn hint_line(hint: Hint) -> &'static str {
    match hint {
        Hint::NestedSet => NESTED_SET,
        Hint::SetOperation => SET_OPERATION,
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
