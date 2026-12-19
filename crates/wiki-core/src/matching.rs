//! The `match` operation, v1's `Wiki.match` with `_search_files`: the lines
//! of a wiki's files that a pattern a user wrote finds, each with its file
//! and its number.
//!
//! The pattern is put to one line at a time through its line filter
//! ([`LineSearch`]), as the body of a page or the value of one line of its
//! frontmatter. The files are read and searched in parallel, and the lines
//! found are returned in the walk's order of the files, whatever the order
//! the work ran in.

use std::collections::VecDeque;
use std::io;
use std::num::NonZeroUsize;
use std::path::Path;
use std::path::PathBuf;

use wiki_format::LineKey;
use wiki_pytext::path::PurePath;
use wiki_pytext::re::CompileError;
use wiki_pytext::re::Flags;
use wiki_pytext::re::LineSearch;
use wiki_pytext::re::Pattern;
use wiki_pytext::re::SearchError;
use wiki_pytext::repr;
use wiki_pytext::text;

use crate::context::Context;
use crate::context::Interrupted;
use crate::evidence::PageMeta;
use crate::evidence::is_closing_fence;
use crate::evidence::opening_fence;
use crate::evidence::parse_atx_heading;
use crate::name;
use crate::name::ResolveNameError;
use crate::notice::Notice;
use crate::parallel;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::Settings;
use crate::temporal::TimeFilter;
use crate::temporal::extract_inline_date;
use crate::temporal::extract_page_dates;
use crate::timing::Stage;
use crate::walk::Listing;
use crate::walk::WalkError;

/// A line a pattern finds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// The file that holds the line, below the wiki's root.
    pub path: RelativePath,
    /// The line's number in its file, counted from 1.
    pub line_number: usize,
    /// The line as the file holds it, its key and quotes kept where the
    /// value of a field was searched.
    pub line: String,
}

/// What detail each matching file should return to the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchMode {
    /// Only whether a file matched (no line numbers or line text retained).
    Paths,
    /// Matching 1-based line numbers (no line text retained).
    LineNumbers,
    /// Matching 1-based line numbers and line text.
    Lines,
}

/// The matches found inside one file under [`match_mode`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileMatch {
    /// The file matched at least once under [`MatchMode::Paths`].
    Path(RelativePath),
    /// The matching 1-based line numbers under [`MatchMode::LineNumbers`].
    LineNumbers {
        /// The file that holds the matching lines.
        path: RelativePath,
        /// Matching 1-based line numbers in file order.
        lines: Vec<usize>,
    },
    /// The matching lines under [`MatchMode::Lines`].
    Lines {
        /// The file that holds the matching lines.
        path: RelativePath,
        /// Matching `(line_number, line)` pairs in file order.
        lines: Vec<(usize, String)>,
    },
}

/// Ordering applied to contextual match groups.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MatchSort {
    /// Preserve the wiki walk's deterministic path order (existing default).
    #[default]
    Walk,
    /// Order by event timestamp descending, undated groups last, breaking ties
    /// by walk order and first line number.
    Recent,
}

/// Options controlling contextual regex matching in [`match_context`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MatchOptions {
    /// Number of leading context lines before each match (`-B` / `-C`).
    pub before: usize,
    /// Number of trailing context lines after each match (`-A` / `-C`).
    pub after: usize,
    /// Maximum number of matching lines emitted per file (`-m`).
    pub max_count: Option<NonZeroUsize>,
    /// Attach the nearest enclosing Markdown heading to each group.
    pub with_heading: bool,
    /// Attach page title and date metadata to each group.
    pub show_meta: bool,
    /// Output ordering for match groups.
    pub sort: MatchSort,
    /// Optional temporal filter (`--after` / `--before`).
    pub time: TimeFilter,
}

/// One line inside a contextual [`MatchGroup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextLine {
    /// 1-based physical line number in the file.
    pub number: usize,
    /// Line text without its trailing line terminator.
    pub text: String,
    /// `true` when this line matched the pattern, `false` when it is context.
    pub matched: bool,
}

/// One contiguous run of matched and context lines within a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchGroup {
    /// File path below the wiki root.
    pub path: RelativePath,
    /// Page metadata when `--show-meta` was requested.
    pub meta: Option<PageMeta>,
    /// Nearest enclosing Markdown heading when `--with-heading` was requested.
    pub heading: Option<String>,
    /// 1-based line number of [`Self::heading`].
    pub heading_line: Option<usize>,
    /// Event date associated with this group (heading date, else page date).
    pub event_date: Option<String>,
    /// Event timestamp in UTC microseconds used for sorting and filtering.
    pub event_at: Option<i64>,
    /// Ordered matching and context lines (1-based line numbers ascending).
    pub lines: Vec<ContextLine>,
}

/// The failure of [`compile`] and [`match_lines`].
#[derive(Debug, thiserror::Error)]
pub enum MatchError {
    /// A block of the settings fails its check.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// Python's `re` rejects the pattern, as v1 words it, with the text of
    /// `re`'s error (D1).
    #[error("Invalid regex {}: {error}", repr::py_repr(.pattern))]
    Invalid {
        /// The pattern.
        pattern: String,
        /// Why Python rejects it.
        error: CompileError,
    },
    /// A number of the pattern holds more digits than Python's `int` reads,
    /// whose `ValueError` v1 lets through.
    #[error(transparent)]
    Digits(CompileError),
    /// The pattern is one Python compiles and the engine does not run: it
    /// holds a construct outside the supported set, or the native engine
    /// does not compile it (D3).
    #[error("{} is a regex this engine does not run", repr::py_repr(.pattern))]
    Unsupported {
        /// The pattern.
        pattern: String,
        /// Why the engine does not run it.
        #[source]
        error: CompileError,
    },
    /// The scope names no folder a search can read.
    #[error(transparent)]
    Scope(ResolveNameError),
    /// The walk of the scope fails.
    #[error(transparent)]
    Walk(WalkError),
    /// A file of the walk cannot be read.
    #[error(transparent)]
    Read(ReadError),
    /// The search of a line runs out of the backtracking engine's stack,
    /// where Python's engine answers (D3).
    #[error("cannot match the regex {} against a line of {path}", repr::py_repr(.pattern))]
    Search {
        /// The pattern.
        pattern: String,
        /// The file that holds the line.
        path: RelativePath,
        /// The error of the search.
        #[source]
        error: SearchError,
    },
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<ResolveNameError> for MatchError {
    fn from(error: ResolveNameError) -> Self {
        match error {
            ResolveNameError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Scope(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WalkError> for MatchError {
    fn from(error: WalkError) -> Self {
        match error {
            WalkError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Walk(error),
        }
    }
}

/// Checks the settings, every block, and then compiles `pattern`, under
/// the flag `i` where `ignore_case` asks, as v1's `match` begins.
///
/// # Errors
///
/// Returns [`MatchError::Settings`] for a block that fails its check,
/// [`MatchError::Invalid`] for a pattern Python rejects,
/// [`MatchError::Digits`] for one with a number longer than `int` reads,
/// and [`MatchError::Unsupported`] for one the engine does not run.
pub fn compile(
    settings: &Settings,
    pattern: &str,
    ignore_case: bool,
) -> Result<LineSearch, MatchError> {
    settings.validate().map_err(MatchError::Settings)?;
    let flags = Flags {
        ignore_case,
        ..Flags::default()
    };
    Pattern::new(pattern, flags)
        .map(LineSearch::new)
        .map_err(|error| match error {
            CompileError::Invalid { .. } => MatchError::Invalid {
                pattern: pattern.to_owned(),
                error,
            },
            CompileError::Digits(_) => MatchError::Digits(error),
            CompileError::Unsupported { .. } | CompileError::Native(_) => MatchError::Unsupported {
                pattern: pattern.to_owned(),
                error,
            },
        })
}

/// Returns the lines of the wiki `listing` lists that `search` finds, as
/// v1's `match` does, once [`compile`] has built the search.
///
/// The scope `name` resolves first, the whole wiki where it is empty. The
/// files searched are each folder's index and its pages, or every file the
/// walk keeps where `all_files` asks, folder by folder in the walk's order.
/// A page's frontmatter is left out of its body, and a file that is no page
/// has no frontmatter. Where `fields` names frontmatter keys, the lines of
/// those fields are searched in place of the body, each by its value
/// ([`wiki_format::field_value`]), and a file with no frontmatter has none
/// to search.
///
/// A file that is gone before it is read is passed over. A page that is not
/// UTF-8 is passed over with a notice, and any other such file in silence.
///
/// # Errors
///
/// Returns [`MatchError::Scope`] for a scope that names no folder, the
/// errors of the walk, [`MatchError::Read`] for a file that cannot be read,
/// [`MatchError::Search`] for a line the search does not finish, and
/// [`MatchError::Interrupted`] where `context` asks the run to stop. Where
/// several files fail, the first in the walk's order is reported, and the
/// notices of the files before it stay in the [`Run`].
pub fn match_lines(
    listing: &mut Listing<'_>,
    search: &LineSearch,
    name: &str,
    fields: Option<&[String]>,
    all_files: bool,
    context: Context<'_>,
) -> Run<Vec<Hit>, MatchError> {
    let Run { result, notices } = match_mode(
        listing,
        search,
        name,
        fields,
        all_files,
        MatchMode::Lines,
        context,
    );
    let result = result.map(|files| {
        let mut hits = Vec::new();
        for file in files {
            if let FileMatch::Lines { path, lines } = file {
                hits.extend(lines.into_iter().map(|(line_number, line)| Hit {
                    path: path.clone(),
                    line_number,
                    line,
                }));
            }
        }
        hits
    });
    Run { result, notices }
}

/// Walks the scope `name` and searches its files as [`match_lines`] does,
/// retaining only the detail requested by `mode`.
///
/// # Errors
///
/// Returns the same errors and notices as [`match_lines`].
pub fn match_mode(
    listing: &mut Listing<'_>,
    search: &LineSearch,
    name: &str,
    fields: Option<&[String]>,
    all_files: bool,
    mode: MatchMode,
    context: Context<'_>,
) -> Run<Vec<FileMatch>, MatchError> {
    let mut notices = Vec::new();
    let result = matched(
        listing,
        search,
        name,
        fields,
        all_files,
        mode,
        context,
        &mut notices,
    );
    Run { result, notices }
}

/// Strips redundant standalone `(?i)` inline global flags from `pattern` when
/// `-i` (`ignore_case`) is already enabled, respecting backslash escapes and
/// character classes (`[...]`) while leaving scoped flags (`(?i:...)`) and
/// multi-flag blocks untouched.
#[must_use]
pub fn normalize_inline_ignore_case(pattern: &str) -> String {
    let bytes = pattern.as_bytes();
    let mut out = String::with_capacity(pattern.len());
    let mut idx = 0_usize;
    let mut in_class = false;
    let mut class_start = false;

    while idx < bytes.len() {
        let byte = bytes[idx];
        if byte == b'\\' && idx + 1 < bytes.len() {
            let next_end = idx + 1 + pattern[idx + 1..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&pattern[idx..next_end]);
            idx = next_end;
            class_start = false;
            continue;
        }
        if in_class {
            if byte == b']' && !class_start {
                in_class = false;
            }
            let ch_len = pattern[idx..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&pattern[idx..idx + ch_len]);
            idx += ch_len;
            class_start = false;
            continue;
        }
        if byte == b'[' {
            in_class = true;
            class_start = true;
            out.push('[');
            idx += 1;
            continue;
        }
        if pattern[idx..].starts_with("(?i)") {
            idx += 4;
            continue;
        }
        let ch_len = pattern[idx..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&pattern[idx..idx + ch_len]);
        idx += ch_len;
    }
    out
}

/// Walks the scope `name` and returns contextual [`MatchGroup`] runs obeying
/// `options` (`-C`/`-A`/`-B`, `-m`, `--with-heading`, `--show-meta`, `--sort`,
/// `--after`/`--before`).
///
/// # Errors
///
/// Returns the same errors and notices as [`match_lines`].
pub fn match_context(
    listing: &mut Listing<'_>,
    search: &LineSearch,
    name: &str,
    fields: Option<&[String]>,
    all_files: bool,
    options: &MatchOptions,
    context: Context<'_>,
) -> Run<Vec<MatchGroup>, MatchError> {
    let mut notices = Vec::new();
    let result = matched_context(
        listing,
        search,
        name,
        fields,
        all_files,
        options,
        context,
        &mut notices,
    );
    Run { result, notices }
}

/// What the contextual search of one file found.
enum SearchedContext {
    /// No eligible groups matched.
    None,
    /// Eligible contextual groups in file order.
    Groups(Vec<MatchGroup>),
    /// Nothing: the file is gone.
    Gone,
    /// Nothing: the file is not UTF-8.
    Undecoded,
}

/// Walks the scope and searches its files with context options in parallel.
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper threading match_context parameters and notice buffer"
)]
fn matched_context(
    listing: &mut Listing<'_>,
    search: &LineSearch,
    name: &str,
    fields: Option<&[String]>,
    all_files: bool,
    options: &MatchOptions,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<MatchGroup>, MatchError> {
    let scope = if name.is_empty() {
        RelativePath::root()
    } else {
        let Run {
            result,
            notices: resolved,
        } = name::resolve_folder(listing, name, context);
        notices.extend(resolved);
        result?
    };
    let Run {
        result,
        notices: walked,
    } = context.time(|| Stage::Walk, || listing.walk(&scope, context));
    notices.extend(walked);
    let files = result?.into_search_files(all_files);
    let field_refs: Option<Vec<&str>> =
        fields.map(|fields| fields.iter().map(String::as_str).collect());
    let root = listing.root();

    let searched = context.time(
        || Stage::Read,
        || {
            parallel::map_with_scratch(
                &files,
                context,
                || MatchScratch {
                    path: PathBuf::new(),
                    bytes: Vec::new(),
                },
                |scratch, path| {
                    Ok::<_, Interrupted>(search_file_context(
                        root,
                        path,
                        search,
                        field_refs.as_deref(),
                        options,
                        context,
                        scratch,
                    ))
                },
            )
        },
    )?;

    let mut groups: Vec<(usize, MatchGroup)> = Vec::new();
    for (walk_idx, (path, item)) in files.into_iter().zip(searched).enumerate() {
        match item? {
            SearchedContext::None | SearchedContext::Gone => {}
            SearchedContext::Groups(file_groups) => {
                for group in file_groups {
                    groups.push((walk_idx, group));
                }
            }
            SearchedContext::Undecoded => {
                if is_page(&path) {
                    notices.push(Notice::ReadSkip {
                        path: path.as_str().to_owned(),
                    });
                }
            }
        }
    }

    if options.sort == MatchSort::Recent {
        groups.sort_by(|(left_idx, left), (right_idx, right)| {
            match (left.event_at, right.event_at) {
                (Some(l), Some(r)) => r.cmp(&l),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
            .then_with(|| left_idx.cmp(right_idx))
            .then_with(|| {
                let left_line = left.lines.first().map_or(0, |l| l.number);
                let right_line = right.lines.first().map_or(0, |l| l.number);
                left_line.cmp(&right_line)
            })
        });
    }

    Ok(groups.into_iter().map(|(_, group)| group).collect())
}

/// Searches one file with leading/trailing context, per-file match count cap,
/// nearest enclosing Markdown heading, page metadata, and temporal filtering.
fn search_file_context(
    root: &Path,
    path: &RelativePath,
    search: &LineSearch,
    fields: Option<&[&str]>,
    options: &MatchOptions,
    context: Context<'_>,
    scratch: &mut MatchScratch,
) -> Result<SearchedContext, MatchError> {
    let text = match read::read_text_into(root, path, &mut scratch.path, &mut scratch.bytes) {
        Ok(text) => text,
        Err(ReadError::Os { error, .. }) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(SearchedContext::Gone);
        }
        Err(ReadError::Decode { .. }) => return Ok(SearchedContext::Undecoded),
        Err(error) => return Err(MatchError::Read(error)),
    };
    let page = is_page(path);
    if fields.is_none() && !search.may_match_text(&text) {
        return Ok(SearchedContext::None);
    }

    let found = |line: &str| -> Result<bool, MatchError> {
        search
            .try_is_match_checking(line, || context.check_interrupt())?
            .map_err(|error| MatchError::Search {
                pattern: search.pattern().as_str().to_owned(),
                path: path.clone(),
                error,
            })
    };

    let needs_meta =
        options.show_meta || options.sort == MatchSort::Recent || !options.time.is_empty();
    let (page_meta, page_event_date, page_event_at, page_created_at) = if page && needs_meta {
        let (frontmatter, _) = wiki_format::parse_page(&text);
        let title = frontmatter
            .as_ref()
            .and_then(|fm| {
                fm.title()
                    .ok()
                    .filter(|t| !t.is_empty())
                    .or_else(|| fm.name().ok().flatten().filter(|n| !n.is_empty()))
            })
            .unwrap_or_else(|| PurePath::stem_of(path.as_str()).to_owned());
        let dates = extract_page_dates(frontmatter.as_ref(), &title);
        let meta = PageMeta {
            title,
            event_date: dates.event_date.clone(),
            event_at: dates.event_at,
            created_at: dates.created_at,
            updated_at: dates.updated_at,
        };
        (
            options.show_meta.then_some(meta),
            dates.event_date,
            dates.event_at,
            dates.created_at,
        )
    } else {
        (None, None, None, None)
    };

    if let Some(fields) = fields {
        let Some((frontmatter, _)) = page
            .then(|| wiki_format::parse_page(&text))
            .and_then(|(frontmatter, body)| frontmatter.map(|block| (block, body)))
        else {
            return Ok(SearchedContext::None);
        };
        if !options.time.is_empty() && !options.time.matches(page_event_at.or(page_created_at)) {
            return Ok(SearchedContext::None);
        }
        let lines: Vec<&str> = text::split_lines(&text).collect();
        let keys = frontmatter.line_keys();
        let max_count = options.max_count.map_or(usize::MAX, NonZeroUsize::get);
        let mut matched_lines = Vec::new();
        for line_number in frontmatter.field_line_ranges(&lines, fields) {
            context.check_interrupt()?;
            if matched_lines.len() >= max_count {
                break;
            }
            let line = lines[line_number - 1];
            let key = match keys.get(&line_number) {
                Some(key) => LineKey::Composed(key),
                None if keys.is_empty() => LineKey::Grammar,
                None => LineKey::Unkeyed,
            };
            let value = wiki_format::field_value(line, key);
            if found(&value)? {
                matched_lines.push(ContextLine {
                    number: line_number,
                    text: line.to_owned(),
                    matched: true,
                });
            }
        }
        if matched_lines.is_empty() {
            return Ok(SearchedContext::None);
        }
        return Ok(SearchedContext::Groups(vec![MatchGroup {
            path: path.clone(),
            meta: page_meta,
            heading: None,
            heading_line: None,
            event_date: page_event_date,
            event_at: page_event_at.or(page_created_at),
            lines: matched_lines,
        }]));
    }

    let (frontmatter, body) = if page {
        wiki_format::split_page(&text)
    } else {
        (None, text.as_ref())
    };
    let exotic_fm = frontmatter.is_some_and(|(block, _)| {
        block.contains(|c: char| {
            matches!(
                c,
                '\r' | '\x0b'
                    | '\x0c'
                    | '\x1c'
                    | '\x1d'
                    | '\x1e'
                    | '\u{0085}'
                    | '\u{2028}'
                    | '\u{2029}'
            )
        })
    });
    if !exotic_fm && frontmatter.is_some() && !search.may_match_text(body) {
        return Ok(SearchedContext::None);
    }

    let body_start = frontmatter.map_or(0, |(_, line_count)| line_count);
    let max_count = options.max_count.map_or(usize::MAX, NonZeroUsize::get);

    /// Enclosing Markdown heading state tracked while scanning a page body.
    struct ActiveHeading {
        line: usize,
        text: String,
        date: Option<(String, i64)>,
    }

    let mut groups: Vec<MatchGroup> = Vec::new();
    let mut active_group: Option<MatchGroup> = None;
    let mut last_emitted_line = 0_usize;
    let mut before_buf: VecDeque<(usize, String)> = VecDeque::with_capacity(options.before + 1);
    let mut pending_after = 0_usize;
    let mut matched_in_file = 0_usize;
    let mut fence: Option<(u8, usize)> = None;
    let mut current_heading: Option<ActiveHeading> = None;
    let track_headings = page
        && (options.with_heading || options.sort == MatchSort::Recent || !options.time.is_empty());

    let flush_group =
        |active: &mut Option<MatchGroup>, out: &mut Vec<MatchGroup>, last_emitted: &mut usize| {
            if let Some(group) = active.take() {
                if let Some(last) = group.lines.last() {
                    *last_emitted = (*last_emitted).max(last.number);
                }
                let effective_ts = group.event_at.or(page_event_at).or(page_created_at);
                if options.time.matches(effective_ts) {
                    out.push(group);
                }
            }
        };

    let mut visit = |line_number: usize, line: &str| -> Result<bool, MatchError> {
        context.check_interrupt()?;

        if track_headings {
            if let Some((fence_char, fence_len)) = fence {
                if is_closing_fence(line, fence_char, fence_len) {
                    fence = None;
                }
            } else if let Some(opened) = opening_fence(line) {
                fence = Some(opened);
            } else if let Some((_, heading_text)) = parse_atx_heading(line) {
                let date = extract_inline_date(&heading_text);
                current_heading = Some(ActiveHeading {
                    line: line_number,
                    text: heading_text,
                    date,
                });
            }
        }

        let is_hit = if matched_in_file < max_count {
            found(line)?
        } else {
            false
        };

        if is_hit {
            matched_in_file += 1;
            let (heading_str, heading_line, heading_date) = match &current_heading {
                Some(active) => (
                    options.with_heading.then(|| active.text.clone()),
                    options.with_heading.then_some(active.line),
                    active.date.clone(),
                ),
                None => (None, None, None),
            };
            let (group_date, group_at) = heading_date
                .map(|(d, ts)| (Some(d), Some(ts)))
                .unwrap_or_else(|| (page_event_date.clone(), page_event_at.or(page_created_at)));

            // Start a new group unless this match overlaps/abuts an active group
            // within the same heading context.
            let can_merge = active_group.as_ref().is_some_and(|group| {
                let last_num = group.lines.last().map_or(0, |l| l.number);
                let earliest_needed = line_number.saturating_sub(options.before);
                let heading_matches = group.heading_line == heading_line;
                heading_matches && earliest_needed <= last_num + 1
            });

            if !can_merge {
                flush_group(&mut active_group, &mut groups, &mut last_emitted_line);
                active_group = Some(MatchGroup {
                    path: path.clone(),
                    meta: page_meta.clone(),
                    heading: heading_str,
                    heading_line,
                    event_date: group_date,
                    event_at: group_at,
                    lines: Vec::new(),
                });
            }

            if let Some(group) = active_group.as_mut() {
                let last_pushed = group.lines.last().map_or(last_emitted_line, |l| l.number);
                let heading_floor = group.heading_line.unwrap_or(1);
                for (ctx_num, ctx_text) in &before_buf {
                    if *ctx_num > last_pushed && *ctx_num >= heading_floor {
                        group.lines.push(ContextLine {
                            number: *ctx_num,
                            text: ctx_text.clone(),
                            matched: false,
                        });
                    }
                }
                group.lines.push(ContextLine {
                    number: line_number,
                    text: line.to_owned(),
                    matched: true,
                });
            }
            if options.before > 0 {
                if before_buf.len() == options.before {
                    before_buf.pop_front();
                }
                before_buf.push_back((line_number, line.to_owned()));
            }
            pending_after = options.after;
            if matched_in_file >= max_count && pending_after == 0 {
                return Ok(true);
            }
        } else {
            if pending_after > 0 {
                if let Some(group) = active_group.as_mut() {
                    group.lines.push(ContextLine {
                        number: line_number,
                        text: line.to_owned(),
                        matched: false,
                    });
                }
                pending_after -= 1;
                if pending_after == 0 && matched_in_file >= max_count {
                    return Ok(true);
                }
            }
            if options.before > 0 {
                if before_buf.len() == options.before {
                    before_buf.pop_front();
                }
                before_buf.push_back((line_number, line.to_owned()));
            }
        }

        Ok(false)
    };

    if exotic_fm {
        for (index, line) in text::split_lines(&text).enumerate().skip(body_start) {
            if visit(index + 1, line)? {
                break;
            }
        }
    } else {
        for (index, line) in text::split_lines(body).enumerate() {
            if visit(body_start + index + 1, line)? {
                break;
            }
        }
    }
    flush_group(&mut active_group, &mut groups, &mut last_emitted_line);

    if groups.is_empty() {
        Ok(SearchedContext::None)
    } else {
        Ok(SearchedContext::Groups(groups))
    }
}

/// What the search of one file found.
enum Searched {
    /// No lines matched.
    None,
    /// At least one line matched under [`MatchMode::Paths`].
    Matched,
    /// Matching 1-based line numbers under [`MatchMode::LineNumbers`].
    LineNumbers(Vec<usize>),
    /// The lines found, by their number and their text, under [`MatchMode::Lines`].
    Lines(Vec<(usize, String)>),
    /// Nothing: the file is gone.
    Gone,
    /// Nothing: the file is not UTF-8.
    Undecoded,
}

/// Walks the scope and searches its files as [`match_mode`] does, and
/// pushes each notice onto `notices` as it is emitted.
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper threading the public match_mode parameters and notice buffer"
)]
fn matched(
    listing: &mut Listing<'_>,
    search: &LineSearch,
    name: &str,
    fields: Option<&[String]>,
    all_files: bool,
    mode: MatchMode,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<FileMatch>, MatchError> {
    let scope = if name.is_empty() {
        RelativePath::root()
    } else {
        let Run {
            result,
            notices: resolved,
        } = name::resolve_folder(listing, name, context);
        notices.extend(resolved);
        result?
    };
    let Run {
        result,
        notices: walked,
    } = context.time(|| Stage::Walk, || listing.walk(&scope, context));
    notices.extend(walked);
    let files = result?.into_search_files(all_files);
    found_mode_owned(
        listing.root(),
        files,
        search,
        fields,
        mode,
        context,
        notices,
    )
}

/// Reads each of `files`, below the wiki's root `root`, and returns the
/// lines `search` finds in them, as [`match_lines`] does once it has
/// walked: the files are read and searched in parallel, and the lines are
/// returned in the order of `files`.
///
/// # Errors
///
/// Returns [`MatchError::Read`], [`MatchError::Search`] and
/// [`MatchError::Interrupted`] as [`match_lines`] does, the first in the
/// order of `files`. The notices of the files before it stay in the
/// [`Run`].
pub fn find_lines(
    root: &Path,
    files: &[RelativePath],
    search: &LineSearch,
    fields: Option<&[String]>,
    context: Context<'_>,
) -> Run<Vec<Hit>, MatchError> {
    let mut notices = Vec::new();
    let result = found_mode(
        root,
        files,
        search,
        fields,
        MatchMode::Lines,
        context,
        &mut notices,
    )
    .map(|matched_files| {
        let mut hits = Vec::new();
        for file in matched_files {
            if let FileMatch::Lines { path, lines } = file {
                hits.extend(lines.into_iter().map(|(line_number, line)| Hit {
                    path: path.clone(),
                    line_number,
                    line,
                }));
            }
        }
        hits
    });
    Run { result, notices }
}

/// Worker-local reusable buffers for reading files in [`search_file`].
struct MatchScratch {
    /// Reusable full filesystem path buffer.
    path: PathBuf,
    /// Reusable raw file byte buffer.
    bytes: Vec<u8>,
}

/// Searches owned `files` in parallel according to `mode`, moving matching
/// paths out of `files` instead of cloning them.
fn found_mode_owned(
    root: &Path,
    files: Vec<RelativePath>,
    search: &LineSearch,
    fields: Option<&[String]>,
    mode: MatchMode,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<FileMatch>, MatchError> {
    let searched = search_all(root, &files, search, fields, mode, context)?;
    let mut matches = Vec::new();
    for (path, searched) in files.into_iter().zip(searched) {
        match searched? {
            Searched::None | Searched::Gone => {}
            Searched::Matched => matches.push(FileMatch::Path(path)),
            Searched::LineNumbers(lines) => {
                if !lines.is_empty() {
                    matches.push(FileMatch::LineNumbers { path, lines });
                }
            }
            Searched::Lines(lines) => {
                if !lines.is_empty() {
                    matches.push(FileMatch::Lines { path, lines });
                }
            }
            Searched::Undecoded => {
                if is_page(&path) {
                    notices.push(Notice::ReadSkip {
                        path: path.as_str().to_owned(),
                    });
                }
            }
        }
    }
    Ok(matches)
}

/// Searches the files in parallel according to `mode`, pushing each notice onto
/// `notices` in file order.
fn found_mode(
    root: &Path,
    files: &[RelativePath],
    search: &LineSearch,
    fields: Option<&[String]>,
    mode: MatchMode,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<FileMatch>, MatchError> {
    let searched = search_all(root, files, search, fields, mode, context)?;
    let mut matches = Vec::new();
    for (path, searched) in files.iter().zip(searched) {
        match searched? {
            Searched::None | Searched::Gone => {}
            Searched::Matched => matches.push(FileMatch::Path(path.clone())),
            Searched::LineNumbers(lines) => {
                if !lines.is_empty() {
                    matches.push(FileMatch::LineNumbers {
                        path: path.clone(),
                        lines,
                    });
                }
            }
            Searched::Lines(lines) => {
                if !lines.is_empty() {
                    matches.push(FileMatch::Lines {
                        path: path.clone(),
                        lines,
                    });
                }
            }
            Searched::Undecoded => {
                // A page may hold the pattern, so its skip is told, where a
                // file under `--all` that is not UTF-8 is expected.
                if is_page(path) {
                    notices.push(Notice::ReadSkip {
                        path: path.as_str().to_owned(),
                    });
                }
            }
        }
    }
    Ok(matches)
}

/// Runs [`search_file`] over `files` in parallel with worker-local reusable I/O
/// buffers, keeping every file's answer in order.
fn search_all(
    root: &Path,
    files: &[RelativePath],
    search: &LineSearch,
    fields: Option<&[String]>,
    mode: MatchMode,
    context: Context<'_>,
) -> Result<Vec<Result<Searched, MatchError>>, Interrupted> {
    let fields: Option<Vec<&str>> =
        fields.map(|fields| fields.iter().map(String::as_str).collect());
    // NOTE: Each file's answer is kept, its failure among them, so the files
    // before the first that fails give their notices, as v1 gives each
    // before it reads the next file.
    context.time(
        || Stage::Read,
        || {
            parallel::map_with_scratch(
                files,
                context,
                || MatchScratch {
                    path: PathBuf::new(),
                    bytes: Vec::new(),
                },
                |scratch, path| {
                    Ok::<_, Interrupted>(search_file(
                        root,
                        path,
                        search,
                        fields.as_deref(),
                        mode,
                        context,
                        scratch,
                    ))
                },
            )
        },
    )
}

/// Reads the file `path` below the wiki's root `root` and searches its
/// lines as [`match_mode`] does: the body, or the lines of `fields`.
///
/// The run's interrupt is checked before each line, so a long file stops
/// at the line it has reached, and between the rounds of a long search of
/// one line, so a line the backtracking engine takes long over stops too.
fn search_file(
    root: &Path,
    path: &RelativePath,
    search: &LineSearch,
    fields: Option<&[&str]>,
    mode: MatchMode,
    context: Context<'_>,
    scratch: &mut MatchScratch,
) -> Result<Searched, MatchError> {
    let text = match read::read_text_into(root, path, &mut scratch.path, &mut scratch.bytes) {
        Ok(text) => text,
        Err(ReadError::Os { error, .. }) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Searched::Gone);
        }
        Err(ReadError::Decode { .. }) => return Ok(Searched::Undecoded),
        Err(error) => return Err(MatchError::Read(error)),
    };
    let page = is_page(path);
    // Reject negative files on the whole decoded text before splitting
    // frontmatter or scanning for exotic line separators: every body line is a
    // substring of `text`.
    if fields.is_none() && !search.may_match_text(&text) {
        return Ok(Searched::None);
    }
    let found = |line: &str| -> Result<bool, MatchError> {
        search
            .try_is_match_checking(line, || context.check_interrupt())?
            .map_err(|error| MatchError::Search {
                pattern: search.pattern().as_str().to_owned(),
                path: path.clone(),
                error,
            })
    };

    if let Some(fields) = fields {
        let Some((frontmatter, _)) = page
            .then(|| wiki_format::parse_page(&text))
            .and_then(|(frontmatter, body)| frontmatter.map(|block| (block, body)))
        else {
            return Ok(Searched::None);
        };
        let lines: Vec<&str> = text::split_lines(&text).collect();
        // Where the composed block names its key lines, a line it does not
        // name opens no key, and the line grammar reads any other block.
        let keys = frontmatter.line_keys();
        let infallible = mode == MatchMode::Paths && search.is_infallible_for_text(&text);
        let mut matched_any = false;
        let mut line_numbers = Vec::new();
        let mut hit_lines = Vec::new();
        for line_number in frontmatter.field_line_ranges(&lines, fields) {
            context.check_interrupt()?;
            let line = lines[line_number - 1];
            let key = match keys.get(&line_number) {
                Some(key) => LineKey::Composed(key),
                None if keys.is_empty() => LineKey::Grammar,
                None => LineKey::Unkeyed,
            };
            let value = wiki_format::field_value(line, key);
            if found(&value)? {
                match mode {
                    MatchMode::Paths => {
                        if infallible {
                            return Ok(Searched::Matched);
                        }
                        matched_any = true;
                    }
                    MatchMode::LineNumbers => line_numbers.push(line_number),
                    MatchMode::Lines => hit_lines.push((line_number, line.to_owned())),
                }
            }
        }
        return Ok(match mode {
            MatchMode::Paths => {
                if matched_any {
                    Searched::Matched
                } else {
                    Searched::None
                }
            }
            MatchMode::LineNumbers => Searched::LineNumbers(line_numbers),
            MatchMode::Lines => Searched::Lines(hit_lines),
        });
    }

    // A file that is no page is searched whole, so its leading `---` pair
    // is body text.
    let (frontmatter, body) = if page {
        wiki_format::split_page(&text)
    } else {
        (None, text.as_ref())
    };
    let exotic_fm = frontmatter.is_some_and(|(block, _)| {
        block.contains(|c: char| {
            matches!(
                c,
                '\r' | '\x0b'
                    | '\x0c'
                    | '\x1c'
                    | '\x1d'
                    | '\x1e'
                    | '\u{0085}'
                    | '\u{2028}'
                    | '\u{2029}'
            )
        })
    });
    if !exotic_fm {
        if mode == MatchMode::Paths
            && let Some(matched) = search.exact_text_match(body)
        {
            context.check_interrupt()?;
            return Ok(if matched {
                Searched::Matched
            } else {
                Searched::None
            });
        }
        if frontmatter.is_some() && !search.may_match_text(body) {
            return Ok(Searched::None);
        }
    }

    // The body is all that follows the frontmatter, so the heading and an
    // index's rows are searched, as `read` returns them.
    let body_start = frontmatter.map_or(0, |(_, line_count)| line_count);
    let infallible = mode == MatchMode::Paths
        && search.is_infallible_for_text(if exotic_fm { &text } else { body });
    let mut matched_any = false;
    let mut line_numbers = Vec::new();
    let mut hit_lines = Vec::new();
    let mut visit = |line_number: usize, line: &str| -> Result<bool, MatchError> {
        context.check_interrupt()?;
        if found(line)? {
            match mode {
                MatchMode::Paths => {
                    if infallible {
                        return Ok(true);
                    }
                    matched_any = true;
                }
                MatchMode::LineNumbers => line_numbers.push(line_number),
                MatchMode::Lines => hit_lines.push((line_number, line.to_owned())),
            }
        }
        Ok(false)
    };
    if exotic_fm {
        for (index, line) in text::split_lines(&text).enumerate().skip(body_start) {
            if visit(index + 1, line)? {
                return Ok(Searched::Matched);
            }
        }
    } else {
        for (index, line) in text::split_lines(body).enumerate() {
            if visit(body_start + index + 1, line)? {
                return Ok(Searched::Matched);
            }
        }
    }
    Ok(match mode {
        MatchMode::Paths => {
            if matched_any {
                Searched::Matched
            } else {
                Searched::None
            }
        }
        MatchMode::LineNumbers => Searched::LineNumbers(line_numbers),
        MatchMode::Lines => Searched::Lines(hit_lines),
    })
}

/// Returns whether the file `path` is a page, a file whose suffix is `.md`.
fn is_page(path: &RelativePath) -> bool {
    PurePath::suffix_of(path.as_str()) == ".md"
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::AtomicBool;

    use wiki_pytext::re::Flags;

    use super::*;

    /// Checks that `search_file` handles `Paths`, `LineNumbers`, and `Lines`
    /// identically across body text, frontmatter `-f` fields, and exotic
    /// Unicode line breaks in frontmatter.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes temporary pages in a fresh tempdir"
    )]
    fn search_file_covers_match_modes_fields_and_exotic_frontmatter() -> anyhow::Result<()> {
        let running = AtomicBool::new(false);
        let context = Context::new(&running);
        let temp = tempfile::tempdir()?;
        let root = temp.path();

        let page_path = RelativePath::walked("note.md".to_owned());
        fs::write(
            root.join("note.md"),
            "---\ntitle: Alpha\u{2028}Beta\ndesc: Needle field\n---\nBody needle line\nSecond needle\n",
        )?;

        let pattern = Pattern::new(
            "needle",
            Flags {
                ignore_case: true,
                ..Flags::default()
            },
        )?;
        let search = LineSearch::new(pattern);

        // Body search with exotic U+2028 inside frontmatter across all three modes.
        let mut scratch = MatchScratch {
            path: PathBuf::new(),
            bytes: Vec::new(),
        };
        let paths = search_file(
            root,
            &page_path,
            &search,
            None,
            MatchMode::Paths,
            context,
            &mut scratch,
        )?;
        assert!(matches!(paths, Searched::Matched));
        let nums = search_file(
            root,
            &page_path,
            &search,
            None,
            MatchMode::LineNumbers,
            context,
            &mut scratch,
        )?;
        let lines = search_file(
            root,
            &page_path,
            &search,
            None,
            MatchMode::Lines,
            context,
            &mut scratch,
        )?;
        let Searched::LineNumbers(num_vec) = nums else {
            panic!("expected line numbers");
        };
        let Searched::Lines(line_vec) = lines else {
            panic!("expected lines");
        };
        assert_eq!(num_vec, vec![5, 6]);
        assert_eq!(
            line_vec,
            vec![
                (5, "Body needle line".to_owned()),
                (6, "Second needle".to_owned()),
            ]
        );

        // Field search across all three modes.
        let fields = ["desc"];
        let f_paths = search_file(
            root,
            &page_path,
            &search,
            Some(&fields),
            MatchMode::Paths,
            context,
            &mut scratch,
        )?;
        assert!(matches!(f_paths, Searched::Matched));
        let f_nums = search_file(
            root,
            &page_path,
            &search,
            Some(&fields),
            MatchMode::LineNumbers,
            context,
            &mut scratch,
        )?;
        assert!(matches!(f_nums, Searched::LineNumbers(ref hits) if hits == &[3]));
        let f_lines = search_file(
            root,
            &page_path,
            &search,
            Some(&fields),
            MatchMode::Lines,
            context,
            &mut scratch,
        )?;
        assert!(matches!(
            f_lines,
            Searched::Lines(ref hits) if hits == &[(3, "desc: Needle field".to_owned())]
        ));

        // Contextual search covers exotic U+2028 frontmatter and `--field` scoping.
        let ctx_body = search_file_context(
            root,
            &page_path,
            &search,
            None,
            &MatchOptions {
                before: 1,
                after: 1,
                max_count: NonZeroUsize::new(1),
                with_heading: true,
                show_meta: true,
                sort: MatchSort::Recent,
                time: TimeFilter::default(),
            },
            context,
            &mut scratch,
        )?;
        assert!(matches!(ctx_body, SearchedContext::Groups(ref g) if g.len() == 1));

        let ctx_field = search_file_context(
            root,
            &page_path,
            &search,
            Some(&fields),
            &MatchOptions {
                max_count: NonZeroUsize::new(1),
                show_meta: true,
                ..MatchOptions::default()
            },
            context,
            &mut scratch,
        )?;
        assert!(matches!(ctx_field, SearchedContext::Groups(ref g) if g.len() == 1));

        // normalize_inline_ignore_case preserves escapes, char classes, and scoped flags.
        assert_eq!(
            normalize_inline_ignore_case(r"\(?i\)|[(?i)]|(?i:foo)|(?i)bar"),
            r"\(?i\)|[(?i)]|(?i:foo)|bar"
        );

        // Additional edge cases: scoped folder, non-UTF-8 page skip, mixed dated/undated recent
        // sort, fenced code heading ignore, non-markdown `all_files`, and non-matching files.
        fs::create_dir_all(root.join("sub"))?;
        fs::write(root.join("sub/_index.md"), "---\nname: Sub\n---\n\n# Sub\n")?;
        fs::write(
            root.join("sub/dated.md"),
            "---\nname: DatedName\nevent_date: '2024-06-01'\n---\n\n\
             ## Real Heading\n```md\n# Fake Heading\n```\nNeedle alpha\n\n\n\nNeedle beta\n",
        )?;
        fs::write(root.join("sub/undated.md"), "# Bare\n\nNeedle undated\n")?;
        fs::write(
            root.join("sub/miss.md"),
            "---\ntitle: Miss\n---\n\nNothing here.\n",
        )?;
        fs::write(root.join("sub/raw.txt"), "Needle plain text\n")?;
        fs::write(root.join("sub/bad.md"), [0xff_u8, 0xfe_u8])?;

        let canon_root = fs::canonicalize(root)?;
        let settings = Settings::new(canon_root.clone(), Vec::new());
        let git =
            crate::git::Git::new(std::iter::empty::<(std::ffi::OsString, std::ffi::OsString)>());
        let mut listing = Listing::new(
            canon_root,
            crate::walk::PatternSource::Settings(&settings),
            &git,
        );
        let ctx_run = match_context(
            &mut listing,
            &search,
            "sub",
            None,
            true,
            &MatchOptions {
                before: 0,
                after: 0,
                max_count: NonZeroUsize::new(2),
                with_heading: true,
                show_meta: true,
                sort: MatchSort::Recent,
                time: TimeFilter::default(),
            },
            context,
        );
        let groups = ctx_run.result?;
        assert!(groups.len() >= 3);
        assert_eq!(groups[0].path.as_str(), "sub/dated.md");
        assert!(
            ctx_run
                .notices
                .iter()
                .any(|n| matches!(n, Notice::ReadSkip { path } if path == "sub/bad.md"))
        );

        // Time filter excludes undated/out-of-range files cleanly.
        let filtered_run = match_context(
            &mut listing,
            &search,
            "sub",
            None,
            false,
            &MatchOptions {
                time: TimeFilter {
                    after: Some(crate::temporal::parse_bound("2025-01-01")?),
                    before: None,
                },
                ..MatchOptions::default()
            },
            context,
        );
        assert!(filtered_run.result?.is_empty());

        // `match_mode` Paths and LineNumbers on matching + non-matching files, plus missing file.
        let paths_run = match_mode(
            &mut listing,
            &search,
            "sub",
            None,
            false,
            MatchMode::Paths,
            context,
        );
        assert!(paths_run.result?.len() >= 2);
        let nums_run = match_mode(
            &mut listing,
            &search,
            "sub",
            None,
            false,
            MatchMode::LineNumbers,
            context,
        );
        assert!(nums_run.result?.len() >= 2);
        let field_miss = match_context(
            &mut listing,
            &search,
            "sub",
            Some(&["title".to_owned()]),
            false,
            &MatchOptions::default(),
            context,
        );
        assert!(field_miss.result?.is_empty());
        let gone_path = RelativePath::walked("sub/does-not-exist.md".to_owned());
        assert!(matches!(
            search_file_context(
                root,
                &gone_path,
                &search,
                None,
                &MatchOptions::default(),
                context,
                &mut scratch,
            )?,
            SearchedContext::Gone
        ));
        Ok(())
    }
}
