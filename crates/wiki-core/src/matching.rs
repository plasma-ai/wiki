//! The `match` operation, v1's `Wiki.match` with `_search_files`: the lines
//! of a wiki's files that a pattern a user wrote finds, each with its file
//! and its number.
//!
//! [`LineSearch`] can rule out a whole file before the search of each
//! body line. A field search tests the value of each line of the field
//! instead. The files are read and searched in parallel, and the lines
//! found are returned in the walk's order of the files, whatever the order
//! the work ran in.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::VecDeque;
use std::io;
use std::num::NonZeroUsize;
use std::path::Path;

use wiki_format::Frontmatter;
use wiki_format::LineKey;
use wiki_pytext::path;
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
use crate::context::from_interruptible;
use crate::evidence::HeadingRecord;
use crate::evidence::HeadingTracker;
use crate::evidence::PageMeta;
use crate::name;
use crate::name::ResolveNameError;
use crate::notice::Notice;
use crate::parallel;
use crate::read::ReadBuffer;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::search::page_meta;
use crate::settings::CheckSettingsError;
use crate::settings::Settings;
use crate::settings::TimestampPolicy;
use crate::temporal::TimeFilter;
use crate::temporal::format_date;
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
#[derive(Debug, Clone, Copy)]
pub enum MatchMode<'a> {
    /// Only whether a file matched (no line numbers or line text retained).
    Paths,
    /// Matching 1-based line numbers (no line text retained).
    LineNumbers,
    /// Matching 1-based line numbers and line text.
    Lines,
    /// Matching lines grouped with their surrounding context.
    Context(MatchOptions, &'a TimestampPolicy),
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
    /// One group of matching lines and context under [`MatchMode::Context`].
    Group(Box<MatchGroup>),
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

/// Options for [`MatchMode::Context`].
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

impl MatchOptions {
    /// Ordering and filtering need dates even if they won't be printed.
    fn needs_metadata(&self) -> bool {
        self.show_meta || self.sort == MatchSort::Recent || !self.time.is_empty()
    }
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
    /// Line number and text of the enclosing heading when requested.
    pub heading: Option<(usize, String)>,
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
    /// `re`'s error.
    #[error("Invalid regex {}: {}", repr::py_repr(.pattern), path::diagnostic(&.error.to_string()))]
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
    /// does not compile it.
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
    /// where Python's engine answers.
    #[error(
        "cannot match the regex {} against a line of {}",
        repr::py_repr(.pattern),
        path::diagnostic(.path.as_str())
    )]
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

from_interruptible!(MatchError, ResolveNameError, Scope);
from_interruptible!(MatchError, WalkError, Walk);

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
/// A file that disappears or becomes a symlink after the walk is passed
/// over. A linked index still fails the run. A page that is not UTF-8 is
/// passed over with a notice, and any other such file in silence.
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
    Run {
        result: result.map(hits),
        notices,
    }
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
    mode: MatchMode<'_>,
    context: Context<'_>,
) -> Run<Vec<FileMatch>, MatchError> {
    let mut notices = Vec::new();
    let result = (|| {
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
        let files = result?.search_files(all_files);
        let searched = search_all(listing.root(), &files, search, fields, mode, context);
        let mut files = matches(files.into_iter().map(Cow::Owned), searched, &mut notices)?;
        // A stable sort keeps the walk and line order for equal dates.
        if let MatchMode::Context(options, _) = mode
            && options.sort == MatchSort::Recent
        {
            files.sort_by_key(|file| match file {
                FileMatch::Group(group) => Reverse(group.event_at),
                _ => unreachable!("a contextual match should return groups"),
            });
        }
        Ok(files)
    })();
    Run { result, notices }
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
    let searched = search_all(root, files, search, fields, MatchMode::Lines, context);
    let result = matches(files.iter().map(Cow::Borrowed), searched, &mut notices).map(hits);
    Run { result, notices }
}

/// Returns one hit for each line found under [`MatchMode::Lines`].
fn hits(files: Vec<FileMatch>) -> Vec<Hit> {
    let mut hits = Vec::new();
    for file in files {
        let FileMatch::Lines { path, lines } = file else {
            unreachable!("a search for lines should keep their text");
        };
        hits.extend(lines.into_iter().map(|(line_number, line)| Hit {
            path: path.clone(),
            line_number,
            line,
        }));
    }
    hits
}

/// What the search of one file found.
enum Searched {
    /// The file is gone or none of its lines matched.
    None,
    /// At least one line matched under [`MatchMode::Paths`].
    Matched,
    /// Matching 1-based line numbers under [`MatchMode::LineNumbers`].
    LineNumbers(Vec<usize>),
    /// The lines found, by their number and their text, under [`MatchMode::Lines`].
    Lines(Vec<(usize, String)>),
    /// Matching lines grouped with their leading and trailing context.
    Groups(Vec<MatchGroup>),
    /// Nothing: the file is not UTF-8.
    Undecoded,
}

/// Collects matches and notices in file order. A walk gives up its paths,
/// while a caller of [`find_lines`] keeps them.
fn matches<'a>(
    files: impl Iterator<Item = Cow<'a, RelativePath>>,
    searched: Vec<Result<Searched, MatchError>>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<FileMatch>, MatchError> {
    let mut matches = Vec::new();
    for (path, searched) in files.zip(searched) {
        match searched? {
            Searched::None => {}
            Searched::Matched => matches.push(FileMatch::Path(path.into_owned())),
            Searched::LineNumbers(lines) => matches.push(FileMatch::LineNumbers {
                path: path.into_owned(),
                lines,
            }),
            Searched::Lines(lines) => matches.push(FileMatch::Lines {
                path: path.into_owned(),
                lines,
            }),
            Searched::Groups(groups) => {
                matches.extend(
                    groups
                        .into_iter()
                        .map(|group| FileMatch::Group(Box::new(group))),
                );
            }
            Searched::Undecoded => {
                // A page may hold the pattern, so its skip is told, where a
                // file under `--all` that is not UTF-8 is expected.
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

/// Runs [`search_file`] over `files` in parallel with worker-local reusable I/O
/// buffers, keeping every file's answer in order.
fn search_all(
    root: &Path,
    files: &[RelativePath],
    search: &LineSearch,
    fields: Option<&[String]>,
    mode: MatchMode<'_>,
    context: Context<'_>,
) -> Vec<Result<Searched, MatchError>> {
    let fields: Option<Vec<&str>> =
        fields.map(|fields| fields.iter().map(String::as_str).collect());
    // NOTE: Each file's answer is kept, its failure among them, so the files
    // before the first that fails give their notices, as v1 gives each
    // before it reads the next file.
    context.time(
        || Stage::Read,
        || {
            parallel::map_with_scratch(files, context, ReadBuffer::default, |scratch, path| {
                search_file(
                    root,
                    path,
                    search,
                    fields.as_deref(),
                    &mode,
                    context,
                    scratch,
                )
            })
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
    mode: &MatchMode<'_>,
    context: Context<'_>,
    scratch: &mut ReadBuffer,
) -> Result<Searched, MatchError> {
    let text = match scratch.read_text(root, path) {
        Ok(text) => text,
        // A fresh walk would also skip the link and everything below it.
        Err(ReadError::Os { error, .. })
            if error.kind() == io::ErrorKind::NotFound
                || error.raw_os_error() == Some(libc::ELOOP) =>
        {
            return Ok(Searched::None);
        }
        Err(ReadError::Decode { .. }) => return Ok(Searched::Undecoded),
        Err(error) => return Err(MatchError::Read(error)),
    };
    // A file that is no page is searched whole, so its leading `---` pair
    // is body text.
    let (frontmatter, body) = if is_page(path) {
        wiki_format::split_page(&text)
    } else {
        (None, text.as_ref())
    };
    // A miss on the body rules out every line. A field value may differ
    // from its spelling after its escapes are read.
    if fields.is_none() {
        let matched = search.text_match(body);
        context.check_interrupt()?;
        match matched {
            Some(false) => return Ok(Searched::None),
            Some(true) if matches!(mode, MatchMode::Paths) => return Ok(Searched::Matched),
            Some(true) | None => {}
        }
    }

    let found = |value: &str| {
        search
            .try_is_match_checking(value, || context.check_interrupt())?
            .map_err(|error| MatchError::Search {
                pattern: search.pattern().as_str().to_owned(),
                path: path.clone(),
                error,
            })
    };
    let start = frontmatter.map_or(0, |(_, line_count)| line_count);
    let block = frontmatter.map(|(block, _)| block);

    // A later line may still fail on the backtracking engine. Only stop at
    // the first hit when every remaining line runs on the automaton.
    let stop_at_hit =
        fields.is_none() && matches!(mode, MatchMode::Paths) && search.is_infallible_for_text(body);
    let mut matched = false;
    let mut line_numbers = Vec::new();
    let mut hit_lines = Vec::new();
    let mut visit = |number: usize, line: &str, value: &str| -> Result<bool, MatchError> {
        context.check_interrupt()?;
        if found(value)? {
            matched = true;
            match mode {
                MatchMode::Paths => return Ok(stop_at_hit),
                MatchMode::LineNumbers => line_numbers.push(number),
                MatchMode::Lines => hit_lines.push((number, line.to_owned())),
                MatchMode::Context(..) => unreachable!("context scans a section at a time"),
            }
        }
        Ok(false)
    };
    if let Some(fields) = fields {
        let Some(block) = block else {
            return Ok(Searched::None);
        };
        let frontmatter = Frontmatter::new(block);
        let lines: Vec<&str> = text::split_lines(block).collect();
        // Where the composed block names its key lines, a line it does not
        // name opens no key, and the line grammar reads any other block.
        let keys = frontmatter.line_keys();
        let key = |number: usize| match keys.get(&number) {
            Some(key) => LineKey::Composed(key),
            None if keys.is_empty() => LineKey::Grammar,
            None => LineKey::Unkeyed,
        };
        let value = |number: usize| wiki_format::field_value(lines[number - 1], key(number));
        let selected = frontmatter.field_line_ranges(&lines, fields);
        if let MatchMode::Context(options, policy) = mode {
            let mut groups = Groups::new(path, Some(&frontmatter), options, policy);
            // An adjacent selected key still opens its own field.
            let continuation = |number| match key(number) {
                LineKey::Composed(_) => false,
                LineKey::Unkeyed => true,
                LineKey::Grammar => {
                    let line = text::lstrip_chars(lines[number - 1], "\u{feff}");
                    wiki_format::key_of(line).is_none()
                }
            };
            let selected: Vec<_> = selected.into_iter().collect();
            for field in selected.chunk_by(|&a, &b| b == a + 1 && continuation(b)) {
                let source = field.iter().map(|&number| (number, lines[number - 1]));
                groups.section(None, source, context, |number, _| found(&value(number)))?;
                if groups.remaining == 0 {
                    break;
                }
            }
            return Ok(Searched::Groups(groups.matches));
        }
        for number in selected {
            if visit(number, lines[number - 1], &value(number))? {
                break;
            }
        }
    } else if let MatchMode::Context(options, policy) = mode {
        let frontmatter = block
            .filter(|_| options.needs_metadata())
            .map(Frontmatter::new);
        let mut groups = Groups::new(path, frontmatter.as_ref(), options, policy);
        groups.body(body, start, context, found)?;
        return Ok(Searched::Groups(groups.matches));
    } else {
        // Both the frontmatter and body count lines by `\n` alone.
        for (index, line) in text::split_lines(body).enumerate() {
            if visit(start + index + 1, line, line)? {
                break;
            }
        }
    }
    if !matched {
        return Ok(Searched::None);
    }
    Ok(match mode {
        MatchMode::Paths => Searched::Matched,
        MatchMode::LineNumbers => Searched::LineNumbers(line_numbers),
        MatchMode::Lines => Searched::Lines(hit_lines),
        MatchMode::Context(..) => unreachable!("context returns groups directly"),
    })
}

/// A dated heading takes precedence over the page's date. For undated
/// pages, use the creation time as a last resort.
fn group_time(meta: Option<&PageMeta>, heading: Option<&HeadingRecord>) -> Option<i64> {
    heading
        .and_then(|h| h.date.as_ref().map(|(_, at)| *at))
        .or_else(|| meta.and_then(|m| m.event_at.or(m.created_at)))
}

impl MatchGroup {
    fn new(
        path: &RelativePath,
        meta: Option<&PageMeta>,
        heading: Option<&HeadingRecord>,
        options: &MatchOptions,
    ) -> Self {
        let event_at = group_time(meta, heading);
        Self {
            path: path.clone(),
            event_date: event_at.and_then(format_date),
            event_at,
            meta: meta.filter(|_| options.show_meta).cloned(),
            heading: heading
                .filter(|_| options.with_heading)
                .map(|h| (h.line_number, h.text.clone())),
            lines: Vec::new(),
        }
    }
}

/// The context groups and remaining match allowance for a single file.
struct Groups<'a> {
    path: &'a RelativePath,
    options: &'a MatchOptions,
    meta: Option<PageMeta>,
    remaining: usize,
    matches: Vec<MatchGroup>,
}

impl<'a> Groups<'a> {
    fn new(
        path: &'a RelativePath,
        frontmatter: Option<&Frontmatter>,
        options: &'a MatchOptions,
        policy: &TimestampPolicy,
    ) -> Self {
        let meta = (is_page(path) && options.needs_metadata())
            .then(|| page_meta(path.as_str(), frontmatter, policy).0);
        Self {
            path,
            options,
            meta,
            remaining: options.max_count.map_or(usize::MAX, NonZeroUsize::get),
            matches: Vec::new(),
        }
    }

    /// A per-file limit in recent order must consider later sections before
    /// choosing the first hit. Equal dates retain source order.
    fn body(
        &mut self,
        body: &str,
        start: usize,
        context: Context<'_>,
        found: impl Fn(&str) -> Result<bool, MatchError>,
    ) -> Result<(), MatchError> {
        let mut sections = Vec::new();
        let mut heading = None;
        let mut first = 0;
        if is_page(self.path) && (self.options.with_heading || self.meta.is_some()) {
            let mut tracker = HeadingTracker::default();
            let mut offset = 0;
            for (index, line) in text::split_lines(body).enumerate() {
                context.check_interrupt()?;
                if let Some(record) = tracker.visit(start + index + 1, line) {
                    sections.push((heading, &body[first..offset]));
                    heading = Some(record);
                    first = offset;
                }
                offset += line.len() + 1;
            }
        }
        sections.push((heading, &body[first..]));
        if self.options.sort == MatchSort::Recent && self.options.max_count.is_some() {
            sections.sort_by_key(|(heading, _)| {
                Reverse(group_time(self.meta.as_ref(), heading.as_ref()))
            });
        }
        for (heading, section) in sections {
            let first = heading.as_ref().map_or(start + 1, |h| h.line_number);
            let lines = text::split_lines(section)
                .enumerate()
                .map(|(index, line)| (first + index, line));
            self.section(heading.as_ref(), lines, context, |_, line| found(line))?;
            if self.remaining == 0 {
                break;
            }
        }
        Ok(())
    }

    /// Collects overlapping windows in one section or field. Borrow leading
    /// lines until a match needs them and never emit the same line twice.
    fn section<'l>(
        &mut self,
        heading: Option<&HeadingRecord>,
        lines: impl Iterator<Item = (usize, &'l str)>,
        context: Context<'_>,
        found: impl Fn(usize, &str) -> Result<bool, MatchError>,
    ) -> Result<(), MatchError> {
        let options = self.options;
        if !options
            .time
            .matches(group_time(self.meta.as_ref(), heading))
        {
            return Ok(());
        }
        let mut before: VecDeque<(usize, &str)> = VecDeque::new();
        let mut after = 0;
        let mut new_group = true;
        for (number, line) in lines {
            context.check_interrupt()?;
            if self.remaining == 0 && after == 0 {
                break;
            }
            let matched = self.remaining > 0 && found(number, line)?;
            if !matched && after == 0 {
                // Dropping a leading line leaves a gap between this window
                // and the next, including when no leading context is wanted.
                if before.len() == options.before {
                    new_group = true;
                    before.pop_front();
                }
                if options.before > 0 {
                    before.push_back((number, line));
                }
                continue;
            }
            if new_group {
                self.matches.push(MatchGroup::new(
                    self.path,
                    self.meta.as_ref(),
                    heading,
                    options,
                ));
                new_group = false;
            }
            let group = self
                .matches
                .last_mut()
                .expect("a match should have a group");
            for (number, text) in before.drain(..) {
                group.lines.push(ContextLine {
                    number,
                    text: text.to_owned(),
                    matched: false,
                });
            }
            group.lines.push(ContextLine {
                number,
                text: line.to_owned(),
                matched,
            });
            if matched {
                self.remaining -= 1;
                after = options.after;
            } else {
                after -= 1;
            }
        }
        Ok(())
    }
}

/// Returns whether the file `path` is a page, a file whose suffix is `.md`.
fn is_page(path: &RelativePath) -> bool {
    PurePath::suffix_of(path.as_str()) == ".md"
}
