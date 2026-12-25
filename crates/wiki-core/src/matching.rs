//! Searches page bodies or decoded frontmatter fields, returning the
//! original source lines. Workers scan files in parallel. Matches, warnings
//! and the first error follow the walk's order.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;

use wiki_pytext::path;
use wiki_pytext::re::CompileError;
use wiki_pytext::re::Flags;
use wiki_pytext::re::LineSearch;
use wiki_pytext::re::Pattern;
use wiki_pytext::re::SearchError;
use wiki_pytext::repr;

use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::evidence::PageMeta;
use crate::matching::scan::ScanResult;
use crate::name;
use crate::name::ResolveNameError;
use crate::notice::Notice;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::Settings;
use crate::settings::TimestampPolicy;
use crate::temporal::TimeFilter;
use crate::timing::Stage;
use crate::walk::Listing;
use crate::walk::WalkError;

mod scan;

/// A matching line and its position in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// The file that holds the line, below the wiki's root.
    pub path: RelativePath,
    /// The line's number in its file, counted from 1.
    pub line_number: usize,
    /// Original line text, including the key and quotes for a field hit.
    pub line: String,
}

/// The detail to retain for each matching file.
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
    /// Preserve the walk's deterministic path order.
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
    pub path: Arc<RelativePath>,
    /// Page metadata when `--show-meta` was requested.
    pub meta: Option<Arc<PageMeta>>,
    /// Line number and text of the enclosing heading when requested.
    pub heading: Option<Arc<(usize, String)>>,
    /// Event date associated with this group (heading date, else page date).
    pub event_date: Option<String>,
    /// Event timestamp in UTC microseconds used for sorting and filtering.
    pub event_at: Option<i64>,
    /// Ordered matching and context lines (1-based line numbers ascending).
    pub lines: Vec<ContextLine>,
}

/// A failure to compile a pattern or search the wiki.
#[derive(Debug, thiserror::Error)]
pub enum MatchError {
    /// A settings block failed validation.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The pattern is invalid under Python's `re` syntax.
    #[error("Invalid regex {}: {}", repr::py_repr(.pattern), path::diagnostic(&.error.to_string()))]
    Invalid {
        /// The pattern.
        pattern: String,
        /// Why Python rejects it.
        error: CompileError,
    },
    /// An integer in the pattern exceeds Python's digit limit.
    #[error(transparent)]
    Digits(CompileError),
    /// The pattern is valid in Python but unsupported by this engine.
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
    /// The backtracking engine exhausted its stack on a line.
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

/// Validates all settings before compiling `pattern` for line searches.
///
/// # Errors
///
/// Returns [`MatchError::Settings`] for a block that fails its check,
/// [`MatchError::Invalid`] for a pattern Python rejects,
/// [`MatchError::Digits`] for an integer over Python's digit limit
/// and [`MatchError::Unsupported`] for an unsupported pattern.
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

/// Searches the named folder or the whole wiki when `name` is empty.
///
/// Searches each folder's index and pages in walk order. With `all_files`,
/// other files are scanned as plain text. Page bodies exclude frontmatter.
/// Supplying `fields` instead searches the [`wiki_format::field_value`] of
/// each selected frontmatter line. An empty field list matches nothing.
///
/// Files that disappear or become symlinks after the walk are skipped,
/// except that a linked index fails the run. Files with invalid UTF-8 are
/// skipped with a notice for pages and silently for other files.
///
/// # Errors
///
/// Returns [`MatchError::Scope`] for an invalid scope, [`MatchError::Walk`]
/// for a failed walk, [`MatchError::Read`] for an unreadable file,
/// [`MatchError::Search`] for a failed line search and [`MatchError::Interrupted`]
/// when asked to stop. The [`Run`] keeps notices up to the first error in
/// walk order.
pub fn match_lines(
    listing: &mut Listing<'_>,
    search: &LineSearch,
    name: &str,
    fields: Option<&[String]>,
    all_files: bool,
    context: Context<'_>,
) -> Run<Vec<Hit>, MatchError> {
    Run::collect(|notices| {
        match_mode(
            listing,
            search,
            name,
            fields,
            all_files,
            MatchMode::Lines,
            context,
        )
        .into_result(notices)
        .map(hits)
    })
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
    Run::collect(|notices| {
        let scope = if name.is_empty() {
            RelativePath::root()
        } else {
            name::resolve_folder(listing, name, context).into_result(notices)?
        };
        let tree = context
            .time(|| Stage::Walk, || listing.walk(&scope, context))
            .into_result(notices)?;
        let files = tree.search_files(all_files);
        let scanned = scan::files(listing.root(), &files, search, fields, mode, context);
        let mut matches = collect_matches(files.into_iter().map(Cow::Owned), scanned, notices)?;

        // A stable sort keeps the walk and line order for equal dates.
        if let MatchMode::Context(options, _) = mode
            && options.sort == MatchSort::Recent
        {
            matches.sort_by_key(|file| match file {
                FileMatch::Group(group) => Reverse(group.event_at),
                _ => unreachable!("a contextual match should return groups"),
            });
        }
        Ok(matches)
    })
}

/// Searches a list of files in parallel and returns hits in input order.
///
/// # Errors
///
/// Returns [`MatchError::Read`], [`MatchError::Search`] or
/// [`MatchError::Interrupted`] as [`match_lines`] does. The [`Run`] keeps
/// notices from the files before the first failure.
pub fn find_lines(
    root: &Path,
    files: &[RelativePath],
    search: &LineSearch,
    fields: Option<&[String]>,
    context: Context<'_>,
) -> Run<Vec<Hit>, MatchError> {
    Run::collect(|notices| {
        let scanned = scan::files(root, files, search, fields, MatchMode::Lines, context);
        collect_matches(files.iter().map(Cow::Borrowed), scanned, notices).map(hits)
    })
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

/// Collects matches and notices in file order. A walk gives up its paths,
/// while a caller of [`find_lines`] keeps them.
fn collect_matches<'a>(
    files: impl Iterator<Item = Cow<'a, RelativePath>>,
    scanned: Vec<Result<ScanResult, MatchError>>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<FileMatch>, MatchError> {
    let mut matches = Vec::new();
    for (path, scanned) in files.zip(scanned) {
        match scanned? {
            ScanResult::NoMatch => {}
            ScanResult::Matched => matches.push(FileMatch::Path(path.into_owned())),
            ScanResult::LineNumbers(lines) => matches.push(FileMatch::LineNumbers {
                path: path.into_owned(),
                lines,
            }),
            ScanResult::Lines(lines) => matches.push(FileMatch::Lines {
                path: path.into_owned(),
                lines,
            }),
            ScanResult::Groups(groups) => {
                matches.extend(
                    groups
                        .into_iter()
                        .map(|group| FileMatch::Group(Box::new(group))),
                );
            }
            ScanResult::UndecodedPage => notices.push(Notice::ReadSkip {
                path: path.as_str().to_owned(),
            }),
        }
    }
    Ok(matches)
}
