//! The `match` operation, v1's `Wiki.match` with `_search_files`: the lines
//! of a wiki's files that a pattern a user wrote finds, each with its file
//! and its number.
//!
//! The pattern is put to one line at a time through its line filter
//! ([`LineSearch`]), as the body of a page or the value of one line of its
//! frontmatter. The files are read and searched in parallel, and the lines
//! found are returned in the walk's order of the files, whatever the order
//! the work ran in.

use std::io;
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
        Ok(())
    }
}
