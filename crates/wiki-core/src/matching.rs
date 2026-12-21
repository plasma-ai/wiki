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
use std::io;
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
use crate::name;
use crate::name::ResolveNameError;
use crate::notice::Notice;
use crate::parallel;
use crate::read::ReadBuffer;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::Settings;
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
    mode: MatchMode,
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
        let searched = search_all(listing.root(), &files, search, fields, mode, context)?;
        matches(files.into_iter().map(Cow::Owned), searched, &mut notices)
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
    let result = (|| {
        let searched = search_all(root, files, search, fields, MatchMode::Lines, context)?;
        matches(files.iter().map(Cow::Borrowed), searched, &mut notices).map(hits)
    })();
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
            parallel::map_with_scratch(files, context, ReadBuffer::default, |scratch, path| {
                Ok::<_, Interrupted>(search_file(
                    root,
                    path,
                    search,
                    fields.as_deref(),
                    mode,
                    context,
                    scratch,
                ))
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
    mode: MatchMode,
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
    // Every body line is a substring of the file. A field value may differ
    // from its spelling after its escapes are read.
    let whole = if fields.is_none() {
        let matched = search.text_match(&text);
        context.check_interrupt()?;
        if matched == Some(false) {
            return Ok(Searched::None);
        }
        matched
    } else {
        None
    };
    // A file that is no page is searched whole, so its leading `---` pair
    // is body text.
    let (frontmatter, body) = if is_page(path) {
        wiki_format::split_page(&text)
    } else {
        (None, text.as_ref())
    };
    if fields.is_none() && mode == MatchMode::Paths {
        let answer = if frontmatter.is_some() {
            search.text_match(body)
        } else {
            whole
        };
        if let Some(matched) = answer {
            context.check_interrupt()?;
            return Ok(if matched {
                Searched::Matched
            } else {
                Searched::None
            });
        }
    }

    // A later line may still fail on the backtracking engine. Only stop at
    // the first hit when every remaining line runs on the automaton.
    let stop_at_hit =
        fields.is_none() && mode == MatchMode::Paths && search.is_infallible_for_text(body);
    let mut matched = false;
    let mut line_numbers = Vec::new();
    let mut hit_lines = Vec::new();
    let mut visit = |number: usize, line: &str, value: &str| -> Result<bool, MatchError> {
        context.check_interrupt()?;
        let found = search
            .try_is_match_checking(value, || context.check_interrupt())?
            .map_err(|error| MatchError::Search {
                pattern: search.pattern().as_str().to_owned(),
                path: path.clone(),
                error,
            })?;
        if found {
            matched = true;
            match mode {
                MatchMode::Paths => return Ok(stop_at_hit),
                MatchMode::LineNumbers => line_numbers.push(number),
                MatchMode::Lines => hit_lines.push((number, line.to_owned())),
            }
        }
        Ok(false)
    };
    if let Some(fields) = fields {
        let Some((block, _)) = frontmatter else {
            return Ok(Searched::None);
        };
        let frontmatter = Frontmatter::new(block);
        let lines: Vec<&str> = text::split_lines(block).collect();
        // Where the composed block names its key lines, a line it does not
        // name opens no key, and the line grammar reads any other block.
        let keys = frontmatter.line_keys();
        for number in frontmatter.field_line_ranges(&lines, fields) {
            let line = lines[number - 1];
            let key = match keys.get(&number) {
                Some(key) => LineKey::Composed(key),
                None if keys.is_empty() => LineKey::Grammar,
                None => LineKey::Unkeyed,
            };
            visit(number, line, &wiki_format::field_value(line, key))?;
        }
    } else {
        // Both the frontmatter and body count lines by `\n` alone.
        let start = frontmatter.map_or(0, |(_, line_count)| line_count);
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
    })
}

/// Returns whether the file `path` is a page, a file whose suffix is `.md`.
fn is_page(path: &RelativePath) -> bool {
    PurePath::suffix_of(path.as_str()) == ".md"
}
