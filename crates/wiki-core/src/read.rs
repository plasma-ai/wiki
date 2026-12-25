//! Reads whole entries, body slices and physical line ranges.
//!
//! Text reads normalize CRLF and lone CR to LF. Plans and search also
//! need the original bytes for line endings and source offsets.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::ops::RangeInclusive;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::path::PathBuf;
use std::sync::LazyLock;

use wiki_pytext::codec;
use wiki_pytext::codec::UnicodeDecodeError;
use wiki_pytext::path;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::text;

use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::name;
use crate::name::ResolveNameError;
use crate::plan::Source;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::walk;
use crate::walk::Listing;

mod file;

pub(crate) use crate::read::file::ReadBuffer;
pub(crate) use crate::read::file::open_folder;
pub(crate) use crate::read::file::open_parent;
pub(crate) use crate::read::file::read_bytes;
pub(crate) use crate::read::file::read_regular;

/// A word in a body slice, a run of non-whitespace characters.
pub static WORD: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"\S+", Flags::default()).expect("the word pattern should compile")
});

/// The unit counted by a body slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// Lines, each ended by `\n` alone.
    Lines,
    /// Matches of [`WORD`], preserving the whitespace between them.
    Words,
    /// Characters, each a code point.
    Chars,
}

/// A zero-based, half-open range in the body of an entry.
///
/// As in Python, negative bounds count from the end and bounds outside
/// the body clamp to the nearest end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slice {
    /// What the bounds count.
    pub unit: Unit,
    /// First unit to include. Defaults to the start of the body.
    pub start: Option<i64>,
    /// First unit to exclude. Defaults to the end of the body.
    pub stop: Option<i64>,
}

/// A 1-based inclusive physical line range matching the coordinates reported
/// by `wiki match` and `wiki search` evidence passages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceLines {
    /// First 1-based physical line (inclusive).
    pub first: NonZeroUsize,
    /// Last 1-based physical line (inclusive, `>= first`).
    pub last: NonZeroUsize,
}

impl SourceLines {
    fn select(self, content: &str) -> (&str, RangeInclusive<usize>) {
        let first = self.first.get();
        let (text, count) = select_lines(content, first - 1..self.last.get());
        // A range past the end of the file ends just before its first line.
        let last = first - 1 + count;
        (text, first..=last)
    }
}

/// One entry in a batched [`read_many`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadRequest<'a> {
    /// File or directory path relative to the wiki root.
    pub name: &'a str,
    /// Optional 1-based inclusive physical line range.
    pub range: Option<SourceLines>,
}

/// One resolved entry returned by [`read_many`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadResult {
    /// Resolved path relative to the wiki root.
    pub path: String,
    /// Full entry content or requested physical line slice.
    pub text: String,
    /// Physical lines returned for a range request, empty past the last line.
    pub lines: Option<RangeInclusive<usize>>,
}

/// A failure to resolve or read an entry.
#[derive(Debug, thiserror::Error)]
pub enum ReadEntryError {
    /// The name resolves to no file.
    #[error(transparent)]
    Resolve(ResolveNameError),
    /// The file cannot be read, or its bytes are not UTF-8.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// Both the resolved path and the content contain invalid UTF-8.
    /// The diagnostic uses Python's surrogate escapes for the path.
    #[error(
        "{}: not valid UTF-8 at byte {start}; re-save the file as UTF-8",
        path::diagnostic(.path)
    )]
    UndecodedName {
        /// The file, below the root.
        path: PathBuf,
        /// Byte offset of the first invalid sequence on disk.
        start: usize,
    },
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(ReadEntryError, ResolveNameError, Resolve);

/// A failure to open, read or decode a file.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// The file contains invalid UTF-8.
    #[error(
        "{}: not valid UTF-8 at byte {start}; re-save the file as UTF-8",
        path::diagnostic(.path.as_str())
    )]
    Decode {
        /// The file.
        path: RelativePath,
        /// Byte offset of the first invalid sequence on disk.
        start: usize,
    },
    /// The operating system failed to open or read the file.
    #[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
    Os {
        /// The file.
        path: PathBuf,
        /// The underlying I/O error.
        error: io::Error,
    },
    /// The path names a directory, FIFO or other non-regular file.
    #[error("Cannot read {} (not a regular file).", path::diagnostic(.path))]
    NotFile {
        /// The file, below the wiki's root.
        path: PathBuf,
    },
    /// A managed index is a symlink, possibly swapped in after the walk.
    #[error("Cannot read {} (a symlink).", path::diagnostic(.path))]
    IndexLink {
        /// The index, below the wiki's root.
        path: PathBuf,
    },
}

impl ReadError {
    fn decode(path: &RelativePath, error: &UnicodeDecodeError) -> Self {
        Self::Decode {
            path: path.clone(),
            start: error.start(),
        }
    }
}

/// Reads a file below `root` as UTF-8 with CRLF and lone CR normalized to LF.
///
/// # Errors
///
/// Returns [`ReadError::Decode`] for invalid UTF-8, [`ReadError::NotFile`]
/// for a non-regular file, [`ReadError::IndexLink`] for a symlink at a
/// managed index and [`ReadError::Os`] for other I/O errors.
pub fn read_text(root: &Path, relative: &RelativePath) -> Result<String, ReadError> {
    let bytes = read_bytes(root, relative)?;
    codec::read_text_owned(bytes).map_err(|error| ReadError::decode(relative, &error))
}

/// Checks for any carriage return in the original bytes, including a lone CR.
///
/// A missing file returns `false`. This check does not require valid UTF-8.
///
/// # Errors
///
/// Returns [`ReadError::NotFile`] for a non-regular file, [`ReadError::IndexLink`]
/// for a symlink at a managed index and [`ReadError::Os`] for other I/O errors.
pub fn has_crlf(root: &Path, relative: &RelativePath) -> Result<bool, ReadError> {
    let bytes = if_present(read_bytes(root, relative))?;
    Ok(bytes.is_some_and(|bytes| bytes.contains(&b'\r')))
}

/// Returns the plan's staged text when available, otherwise the text on disk.
///
/// # Errors
///
/// Returns the errors of [`read_text`], except that a missing file returns
/// `Ok(None)`.
pub fn current_text(
    root: &Path,
    relative: &RelativePath,
    overlay: Option<&HashMap<RelativePath, String>>,
) -> Result<Option<String>, ReadError> {
    if let Some(staged) = overlay.and_then(|overlay| overlay.get(relative)) {
        return Ok(Some(staged.clone()));
    }
    if_present(read_text(root, relative))
}

/// Treats a missing file as absent at the time of the read. A separate
/// existence check could race with a removal.
fn if_present<T>(read: Result<T, ReadError>) -> Result<Option<T>, ReadError> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(ReadError::Os { error, .. }) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Reads a plan's baseline text and line endings from the same bytes.
pub(crate) fn read_source(root: &Path, relative: &RelativePath) -> Result<Source, ReadError> {
    source(relative, read_bytes(root, relative))
}

/// Reads the baseline through the folder the caller will write into.
pub(crate) fn read_source_at(
    root: &Path,
    relative: &RelativePath,
    parent: &OwnedFd,
) -> Result<Source, ReadError> {
    let bytes = file::read_page_at(root, Path::new(relative.as_str()), parent);
    source(relative, bytes)
}

fn source(relative: &RelativePath, read: Result<Vec<u8>, ReadError>) -> Result<Source, ReadError> {
    let Some(bytes) = if_present(read)? else {
        return Ok(Source {
            text: None,
            crlf: false,
        });
    };
    let (text, crlf) =
        codec::read_text_with_crlf(bytes).map_err(|error| ReadError::decode(relative, &error))?;
    Ok(Source {
        text: Some(text),
        crlf,
    })
}

/// Resolves an entry and reads it whole or returns a slice of its body.
///
/// A bounded slice strips whitespace from the edges of the body before
/// counting units. It keeps Markdown frontmatter and appends a newline.
/// A slice with neither bound returns the whole file unchanged apart from
/// newline normalization.
///
/// # Errors
///
/// Returns [`ReadEntryError::Resolve`] if [`name::resolve_path`] fails,
/// [`ReadEntryError::Read`] for a file error and [`ReadEntryError::UndecodedName`]
/// when both a link target's path and its content contain invalid UTF-8.
/// A stop during resolution or before slicing returns [`ReadEntryError::Interrupted`].
/// The [`Run`] keeps notices from resolution even on failure.
pub fn read(
    listing: &mut Listing<'_>,
    name: &str,
    slice: Option<Slice>,
    context: Context<'_>,
) -> Run<String, ReadEntryError> {
    Run::collect(|notices| {
        let path = name::resolve_path(listing, name, context).into_result(notices)?;
        let root = listing.root();
        let relative = Path::new(name::relpath(root, &path));
        let content = read_entry(root, relative)?;
        let Some(slice) = slice.filter(|slice| slice.start.is_some() || slice.stop.is_some())
        else {
            return Ok(content);
        };
        context.check_interrupt()?;
        Ok(slice.apply(&path::py_display(relative), &content))
    })
}

/// Reads entries in request order, reading each resolved file once.
///
/// A physical line range includes frontmatter and stops at the end of
/// the file. It does not include the last selected line's terminator.
///
/// # Errors
///
/// Returns the first [`ReadEntryError`] in request order, keeping notices
/// up to that point and returning no partial results.
pub fn read_many(
    listing: &mut Listing<'_>,
    requests: &[ReadRequest<'_>],
    context: Context<'_>,
) -> Run<Vec<ReadResult>, ReadEntryError> {
    // Different names can resolve to the same file. Find its last use so
    // a batch of excerpts need not hold every whole page in memory.
    let mut files = HashMap::new();
    let mut plan = Vec::with_capacity(requests.len());
    for (index, request) in requests.iter().enumerate() {
        let run = name::resolve_path(listing, request.name, context);
        let failed = run.result.is_err();
        if let Ok(path) = &run.result {
            files.insert(
                path.clone(),
                BatchFile {
                    last_request: index,
                    text: None,
                },
            );
        }
        plan.push((run, request.range));
        if failed || context.check_interrupt().is_err() {
            break;
        }
    }

    // An earlier read failure takes precedence over a later resolution
    // failure and suppresses that resolution's notices.
    Run::collect(|notices| {
        let root = listing.root();
        let mut results = Vec::with_capacity(plan.len());
        for (index, (run, range)) in plan.into_iter().enumerate() {
            context.check_interrupt()?;
            let path = run.into_result(notices)?;
            let relative = Path::new(name::relpath(root, &path));
            let file = files
                .get_mut(&path)
                .expect("the plan should include every resolved file");
            let content = file.read(root, relative, index)?;
            let (text, lines) = match range {
                Some(range) => {
                    let (text, lines) = range.select(&content);
                    (text.to_owned(), Some(lines))
                }
                None => (content.into_owned(), None),
            };
            results.push(ReadResult {
                path: path::py_display(relative),
                text,
                lines,
            });
        }
        Ok(results)
    })
}

struct BatchFile {
    last_request: usize,
    text: Option<String>,
}

impl BatchFile {
    /// Lets the last request take ownership of the complete text.
    fn read(
        &mut self,
        root: &Path,
        relative: &Path,
        index: usize,
    ) -> Result<Cow<'_, str>, ReadEntryError> {
        let text = match self.text.take() {
            Some(text) => text,
            None => read_entry(root, relative)?,
        };
        if index == self.last_request {
            Ok(Cow::Owned(text))
        } else {
            Ok(Cow::Borrowed(self.text.insert(text)))
        }
    }
}

fn read_entry(root: &Path, relative: &Path) -> Result<String, ReadEntryError> {
    if let Some(name) = relative.to_str() {
        let path = RelativePath::new(name)
            .expect("a resolved file inside the root should be a path below it");
        return Ok(read_text(root, &path)?);
    }
    // An explicit alias can reach a non-UTF-8 path that a walk cannot list.
    let bytes = file::read_page(root, relative)?;
    codec::read_text_owned(bytes).map_err(|error| ReadEntryError::UndecodedName {
        path: relative.to_path_buf(),
        start: error.start(),
    })
}

impl Slice {
    fn apply(self, path: &str, content: &str) -> String {
        let (frontmatter, body) = if walk::is_page(path) {
            wiki_format::split_page(content)
        } else {
            (None, content)
        };
        let selected = self.select(text::strip(body));
        match frontmatter {
            Some((block, _)) if selected.is_empty() => format!("{block}\n"),
            Some((block, _)) => format!("{block}\n\n{selected}\n"),
            None => format!("{selected}\n"),
        }
    }

    fn select(self, body: &str) -> &str {
        match self.unit {
            Unit::Lines => {
                let range = self.bounds(text::split_lines(body).count());
                select_lines(body, range).0
            }
            Unit::Words => {
                // Keep the original spacing between the selected words.
                let words: Vec<_> = WORD.finditer(body).map(|word| word.range()).collect();
                let chosen = &words[self.bounds(words.len())];
                match (chosen.first(), chosen.last()) {
                    (Some(first), Some(last)) => &body[first.start..last.end],
                    _ => "",
                }
            }
            Unit::Chars => {
                let chosen = self.bounds(text::len(body));
                &body[text::offset(body, chosen.start)..text::offset(body, chosen.end)]
            }
        }
    }

    fn bounds(self, len: usize) -> Range<usize> {
        let clamp = |bound: i64| {
            let distance = usize::try_from(bound.unsigned_abs()).unwrap_or(usize::MAX);
            if bound < 0 {
                len.saturating_sub(distance)
            } else {
                distance.min(len)
            }
        };
        let start = self.start.map_or(0, clamp);
        let stop = self.stop.map_or(len, clamp);
        start..stop.max(start)
    }
}

/// Returns the text and actual line count for a zero-based half-open range.
/// A single empty line and a range past the end both have empty text.
fn select_lines(content: &str, range: Range<usize>) -> (&str, usize) {
    let mut lines = text::split_lines(content).take(range.end).skip(range.start);
    let Some(first) = lines.next() else {
        return ("", 0);
    };
    let mut bytes = content
        .substr_range(first)
        .expect("the first line comes from the file");
    let mut count = 1;
    for line in lines {
        // Newlines have already been normalized to a single LF.
        bytes.end += 1 + line.len();
        count += 1;
    }
    (&content[bytes.start..bytes.end], count)
}
