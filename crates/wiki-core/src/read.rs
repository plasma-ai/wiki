//! The reads of a wiki's files, as v1's `Wiki` reads them (`_read_text`,
//! `_has_crlf` and `_current_text`): text as UTF-8 with every line end
//! written as `\n`, and the bytes of a file only where a carriage return in
//! them is asked about. And the `read` operation, v1's `Wiki.read` with its
//! `_slice`: the text of the entry a name names, whole or a slice of it.
//!
//! A file is named by its path below the wiki's root, as v1's walk spells
//! it. A message names the file so, and a plan's staged text is found under
//! that spelling.
//!
//! Every read of a file goes through one opener, `read_regular`, which
//! refuses a file that is not regular, such as a FIFO standing as an index
//! or raced into a page's place, whose read would wait for a writer.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io;
use std::io::Read as _;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::str;
use std::sync::LazyLock;

use wiki_pytext::codec;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::text;

use crate::context::Context;
use crate::context::Interrupted;
use crate::name;
use crate::name::ResolveNameError;
use crate::plan::Source;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::walk::Listing;

/// A word of a page's body, as `read` slices the body by words: a run of
/// characters that are not white space.
pub static WORD: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"\S+", Flags::default()).expect("the gateway should compile the word")
});

/// What `read` slices the body of an entry by, as v1's `on` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// Lines, each ended by `\n` alone.
    Lines,
    /// Words, each a match of [`WORD`]; the text between the first word
    /// and the last keeps its white space.
    Words,
    /// Characters, each a code point.
    Chars,
}

/// The part of an entry's body `read` returns: the units from `start` up to
/// `stop`, as a slice of Python's takes them, a negative bound counted from
/// the end and a bound past either end taken at that end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slice {
    /// What the bounds count.
    pub unit: Unit,
    /// The first unit, or the first of the body where `None`.
    pub start: Option<i64>,
    /// The unit after the last, or the end of the body where `None`.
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
    /// First 1-based physical line returned when a range was requested.
    pub line_start: Option<usize>,
    /// Last 1-based physical line returned when a range was requested.
    pub line_end: Option<usize>,
}

/// The failure of [`read`].
#[derive(Debug, thiserror::Error)]
pub enum ReadEntryError {
    /// The name resolves to no file.
    #[error(transparent)]
    Resolve(ResolveNameError),
    /// The file cannot be read, or its bytes are not UTF-8.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// The file, whose path below the root is not UTF-8, holds bytes that
    /// are not UTF-8, as v1's `PageDecodeError` words it: the path is shown
    /// as Python shows the surrogate escape of each byte that does not
    /// decode.
    #[error(
        "{}: not valid UTF-8 at byte {start}; re-save the file as UTF-8",
        path::py_display(.path)
    )]
    UndecodedName {
        /// The file, below the root.
        path: PathBuf,
        /// Where in the file the first byte that does not decode is.
        start: usize,
    },
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<ResolveNameError> for ReadEntryError {
    fn from(error: ResolveNameError) -> Self {
        match error {
            ResolveNameError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Resolve(error),
        }
    }
}

/// The failure of a read of a wiki's file.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// The file holds bytes that are not UTF-8, as v1's `PageDecodeError`
    /// words it.
    #[error("{path}: not valid UTF-8 at byte {start}; re-save the file as UTF-8")]
    Decode {
        /// The file.
        path: RelativePath,
        /// Where in the file the first byte that does not decode is.
        start: usize,
    },
    /// The file cannot be read, as Python's `OSError` of the read words it,
    /// with the file.
    #[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
    Os {
        /// The file.
        path: PathBuf,
        /// The error of the read.
        error: io::Error,
    },
    /// The file is not a regular file, such as a FIFO, whose read would wait
    /// for a writer, or a folder, in the words the settings file is refused
    /// in.
    #[error("Cannot read {} (not a regular file).", path::py_display(.path))]
    NotFile {
        /// The file, below the wiki's root.
        path: PathBuf,
    },
}

/// Reads the file `relative` below the wiki's root `root` as v1's
/// `_read_text` does: as UTF-8, with each `\r\n` and each other `\r` written
/// as `\n`.
///
/// # Errors
///
/// Returns [`ReadError::Decode`], which names the file, for bytes that are
/// not UTF-8, [`ReadError::NotFile`] for a file that is not regular, and
/// [`ReadError::Os`] where the file cannot be read, a file that is gone
/// among them.
pub fn read_text(root: &Path, relative: &RelativePath) -> Result<String, ReadError> {
    let bytes = read_regular(root, Path::new(relative.as_str()))?;
    codec::read_text_owned(bytes).map_err(|error| ReadError::Decode {
        path: relative.clone(),
        start: error.start(),
    })
}

/// Returns whether the file `relative` below the wiki's root `root` holds a
/// carriage return, as v1's `_has_crlf` does: a read as text writes each
/// line end as `\n`, so only the bytes show one. A file that is gone holds
/// none.
///
/// # Errors
///
/// Returns [`ReadError::NotFile`] for a file that is not regular, and
/// [`ReadError::Os`] where the file is there and cannot be read.
pub fn has_crlf(root: &Path, relative: &RelativePath) -> Result<bool, ReadError> {
    match read_regular(root, Path::new(relative.as_str())) {
        Ok(bytes) => Ok(bytes.contains(&b'\r')),
        Err(ReadError::Os { error, .. }) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Returns the text of the file `relative` below the wiki's root `root`, as
/// v1's `_current_text` does: the text `overlay` holds for it, where a plan
/// has staged one, or else the text [`read_text`] reads, or `None` for a
/// file that is gone.
///
/// The file is read, not first asked whether it is there, so a file that
/// is gone before the read reads as gone.
///
/// # Errors
///
/// Returns the errors of [`read_text`], but for a file that is gone.
pub fn current_text(
    root: &Path,
    relative: &RelativePath,
    overlay: Option<&HashMap<RelativePath, String>>,
) -> Result<Option<String>, ReadError> {
    if let Some(staged) = overlay.and_then(|overlay| overlay.get(relative)) {
        return Ok(Some(staged.clone()));
    }
    match read_text(root, relative) {
        Ok(text) => Ok(Some(text)),
        Err(ReadError::Os { error, .. }) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Reads the file `relative` below the wiki's root `root` once, as a plan
/// and a write read one: its text, as [`read_text`] reads it, or `None` for
/// a file that is gone, and whether its bytes hold a carriage return, which
/// v1's `_has_crlf` reads the file again to tell.
///
/// # Errors
///
/// Returns [`ReadError::Decode`] for bytes that are not UTF-8,
/// [`ReadError::NotFile`] for a file that is not regular and
/// [`ReadError::Os`] for a file there that cannot be read.
pub(crate) fn read_source(root: &Path, relative: &RelativePath) -> Result<Source, ReadError> {
    let bytes = match read_regular(root, Path::new(relative.as_str())) {
        Ok(bytes) => bytes,
        Err(ReadError::Os { error, .. }) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Source {
                text: None,
                crlf: false,
            });
        }
        Err(error) => return Err(error),
    };
    let (text, crlf) = codec::read_text_with_crlf(bytes).map_err(|error| ReadError::Decode {
        path: relative.clone(),
        start: error.start(),
    })?;
    Ok(Source {
        text: Some(text),
        crlf,
    })
}

/// Returns the text of the entry `name` names in the wiki `listing` lists,
/// as v1's `Wiki.read` does: the file [`name::resolve_path`] resolves the
/// name to, read as [`read_text`] reads it, whole, or the part of its body
/// `slice` names.
///
/// A slice keeps a Markdown file's frontmatter: the block, an empty line and
/// the slice, then a line break. The body is cut out of the text without
/// the white space around it, so the bounds count from its first unit. A
/// slice with neither bound returns the file whole, as no slice does.
///
/// # Errors
///
/// Returns the errors of [`name::resolve_path`] and of [`read_text`]. A
/// resolved file whose path below the root is not UTF-8, which a link
/// leads to, is read by its bytes, and fails as
/// [`ReadEntryError::UndecodedName`] where its own bytes are not UTF-8;
/// [`ReadEntryError::Interrupted`] is returned where `context` asks the run
/// to stop before the text is sliced. The notices of the resolution stay in
/// the [`Run`].
pub fn read(
    listing: &mut Listing<'_>,
    name: &str,
    slice: Option<Slice>,
    context: Context<'_>,
) -> Run<String, ReadEntryError> {
    let Run { result, notices } = name::resolve_path(listing, name, context);
    let result = result
        .map_err(ReadEntryError::from)
        .and_then(|path| read_entry(listing.root(), &path, slice, context));
    Run { result, notices }
}

/// Reads multiple entries or 1-based physical line ranges in a single pass,
/// sharing one [`Listing`], reading repeated paths from disk once, preserving
/// request order, and validating all requests atomically before returning.
///
/// # Errors
///
/// Returns the first [`ReadEntryError`] encountered in request order, keeping
/// notices emitted before the failure in the [`Run`].
pub fn read_many(
    listing: &mut Listing<'_>,
    requests: &[ReadRequest<'_>],
    context: Context<'_>,
) -> Run<Vec<ReadResult>, ReadEntryError> {
    let mut notices = Vec::new();
    let result = read_many_inner(listing, requests, context, &mut notices);
    Run { result, notices }
}

/// Executes [`read_many`], pushing resolution notices onto `notices`.
fn read_many_inner(
    listing: &mut Listing<'_>,
    requests: &[ReadRequest<'_>],
    context: Context<'_>,
    notices: &mut Vec<crate::notice::Notice>,
) -> Result<Vec<ReadResult>, ReadEntryError> {
    let mut resolved_items: Vec<(PathBuf, String, Option<SourceLines>)> =
        Vec::with_capacity(requests.len());
    for request in requests {
        context.check_interrupt()?;
        let Run {
            result,
            notices: item_notices,
        } = name::resolve_path(listing, request.name, context);
        notices.extend(item_notices);
        let full_path = result.map_err(ReadEntryError::from)?;
        let rel = name::relpath(listing.root(), &full_path);
        let shown = path::py_display(Path::new(&rel));
        resolved_items.push((full_path, shown, request.range));
    }

    let root = listing.root();
    let mut cache: HashMap<PathBuf, String> = HashMap::new();
    let mut out = Vec::with_capacity(resolved_items.len());

    for (full_path, shown, range) in resolved_items {
        context.check_interrupt()?;
        if !cache.contains_key(&full_path) {
            let content = read_entry(root, &full_path, None, context)?;
            cache.insert(full_path.clone(), content);
        }
        let content = &cache[&full_path];
        match range {
            None => out.push(ReadResult {
                path: shown,
                text: content.clone(),
                line_start: None,
                line_end: None,
            }),
            Some(lines_range) => {
                let (sliced_text, actual_start, actual_end) =
                    slice_physical_lines(content, lines_range);
                out.push(ReadResult {
                    path: shown,
                    text: sliced_text,
                    line_start: Some(actual_start),
                    line_end: Some(actual_end),
                });
            }
        }
    }
    Ok(out)
}

/// Slices 1-based inclusive physical lines from `content` without stripping
/// frontmatter.
fn slice_physical_lines(content: &str, range: SourceLines) -> (String, usize, usize) {
    let lines: Vec<&str> = text::split_lines(content).collect();
    let first = range.first.get();
    let last = range.last.get();
    if lines.is_empty() || first > lines.len() {
        return (String::new(), first, first.saturating_sub(1));
    }
    let start_idx = first - 1;
    let end_idx = last.min(lines.len()) - 1;
    let text_out = lines[start_idx..=end_idx].join("\n");
    (text_out, first, end_idx + 1)
}

/// Reads the resolved file `path` below the wiki's root `root`, and slices
/// it as [`read`] does.
fn read_entry(
    root: &Path,
    path: &Path,
    slice: Option<Slice>,
    context: Context<'_>,
) -> Result<String, ReadEntryError> {
    let spelled = name::relpath(root, path);
    // A name that leads through a link to a file whose path is not UTF-8,
    // which a managed name cannot be (D4), is read by its bytes, as v1
    // reads any file the link leads to.
    let content = match str::from_utf8(spelled.as_bytes()) {
        // The path is spelled from a resolved file inside the root, so it
        // has no empty name, `.` or `..`.
        Ok(text) => read_text(
            root,
            &RelativePath::new(text)
                .expect("a resolved file inside the root should be a path below it"),
        )?,
        Err(_) => read_undecoded_name(root, Path::new(&spelled))?,
    };
    let Some(slice) = slice.filter(|slice| slice.start.is_some() || slice.stop.is_some()) else {
        return Ok(content);
    };
    context.check_interrupt()?;
    let shown = path::py_display(Path::new(&spelled));
    Ok(sliced(&content, &shown, slice))
}

/// Reads the file `relative` below the wiki's root `root`, whose path is
/// not UTF-8, as [`read_text`] reads a file.
///
/// # Errors
///
/// Returns [`ReadEntryError::UndecodedName`] for bytes that are not UTF-8,
/// [`ReadError::NotFile`] for a file that is not regular, and
/// [`ReadError::Os`] where the file cannot be read.
fn read_undecoded_name(root: &Path, relative: &Path) -> Result<String, ReadEntryError> {
    let bytes = read_regular(root, relative)?;
    codec::read_text(&bytes)
        .map(|text| text.into_owned())
        .map_err(|error| ReadEntryError::UndecodedName {
            path: relative.to_path_buf(),
            start: error.start(),
        })
}

/// Maximum byte buffer capacity retained across repeated scratch reads so one
/// unusually large file does not permanently bloat a worker's RSS.
const MAX_REUSED_BYTES: usize = 256 * 1024;

/// Reads the file `relative` below `root` into reusable `path_buf` and `bytes`
/// scratch storage and decodes it as UTF-8 with universal newlines, returning
/// a borrowed `&str` whenever the file is LF-only UTF-8.
///
/// # Errors
///
/// Returns the same errors as [`read_text`].
pub(crate) fn read_text_into<'b>(
    root: &Path,
    relative: &RelativePath,
    path_buf: &mut PathBuf,
    bytes: &'b mut Vec<u8>,
) -> Result<std::borrow::Cow<'b, str>, ReadError> {
    read_regular_into(root, Path::new(relative.as_str()), path_buf, bytes)?;
    codec::read_text(bytes).map_err(|error| ReadError::Decode {
        path: relative.clone(),
        start: error.start(),
    })
}

/// Reads the bytes of `relative` below `root` into reusable `path_buf` and
/// `bytes` buffers, keeping all `O_NONBLOCK` and regular-file checks of
/// [`read_regular`].
fn read_regular_into(
    root: &Path,
    relative: &Path,
    path_buf: &mut PathBuf,
    bytes: &mut Vec<u8>,
) -> Result<(), ReadError> {
    path_buf.clear();
    path_buf.push(root);
    path_buf.push(relative);
    if bytes.capacity() > MAX_REUSED_BYTES {
        *bytes = Vec::new();
    } else {
        bytes.clear();
    }
    let mut read = || -> io::Result<bool> {
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&*path_buf)?;
        let metadata = file.metadata()?;
        if !metadata.file_type().is_file() {
            return Ok(false);
        }
        file.read_to_end(bytes)?;
        Ok(true)
    };
    match read() {
        Ok(true) => Ok(()),
        Ok(false) => Err(ReadError::NotFile {
            path: relative.to_path_buf(),
        }),
        Err(error) => Err(ReadError::Os {
            path: path_buf.clone(),
            error,
        }),
    }
}

/// Reads the bytes of the file `relative` below the wiki's root `root`, the
/// one opener of every read of a page, an index or the word-count cache,
/// as v1's `_open_file` opens one: the open does not wait (`O_NONBLOCK`),
/// as an open of a FIFO waits for a writer, and the file is judged on the
/// open handle, which no later swap of its name changes. A regular file is
/// read on that handle: `O_NONBLOCK` changes no read of a regular file, so
/// the flag stays.
///
/// # Errors
///
/// Returns [`ReadError::NotFile`] for a file that is not regular, and
/// [`ReadError::Os`] where the file cannot be opened or read, a file that
/// is gone and one larger than memory holds among them.
pub(crate) fn read_regular(root: &Path, relative: &Path) -> Result<Vec<u8>, ReadError> {
    let path = root.join(relative);
    let read = || -> io::Result<Option<Vec<u8>>> {
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.file_type().is_file() {
            return Ok(None);
        }
        // The read reserves the file's size with a reservation that can
        // fail, so a size past what memory holds fails the read, not the
        // process.
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    };
    match read() {
        Ok(Some(bytes)) => Ok(bytes),
        Ok(None) => Err(ReadError::NotFile {
            path: relative.to_path_buf(),
        }),
        Err(error) => Err(ReadError::Os { path, error }),
    }
}

/// Returns the part of `content`, the text of the file `path`, that `slice`
/// names, as v1's `_slice` does.
fn sliced(content: &str, path: &str, slice: Slice) -> String {
    // A Markdown file's frontmatter is lifted off, so the slice is put back
    // below it as a valid page.
    let (frontmatter, body) = if PurePath::new(path).suffix() == ".md" {
        let (frontmatter, body) = wiki_format::parse_page(content);
        (frontmatter.map(|block| block.as_str().to_owned()), body)
    } else {
        (None, content)
    };
    let body = text::strip(body);
    let result = match slice.unit {
        Unit::Lines => {
            let lines: Vec<&str> = text::split_lines(body).collect();
            lines[bounds(lines.len(), slice)].join("\n")
        }
        Unit::Words => {
            // The text from the first chosen word to the last keeps its
            // spacing.
            let words: Vec<Range<usize>> = WORD.finditer(body).map(|word| word.range()).collect();
            let chosen = &words[bounds(words.len(), slice)];
            match (chosen.first(), chosen.last()) {
                (Some(first), Some(last)) => body[first.start..last.end].to_owned(),
                _ => String::new(),
            }
        }
        Unit::Chars => {
            let chosen = bounds(text::len(body), slice);
            let start = text::offset(body, chosen.start);
            let end = text::offset(body, chosen.end);
            body[start..end].to_owned()
        }
    };
    let parts: Vec<&str> = [frontmatter.as_deref().unwrap_or_default(), result.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    parts.join("\n\n") + "\n"
}

/// Returns the indices of a sequence of `len` items that `slice` takes, as
/// a slice of Python's with a step of 1 does: a negative bound counts from
/// the end, a bound outside the sequence is taken at its nearer end, and a
/// stop before the start takes nothing.
fn bounds(len: usize, slice: Slice) -> Range<usize> {
    let clamp = |bound: i64| -> usize {
        let len = i64::try_from(len).expect("a sequence in memory should be shorter than i64::MAX");
        let index = if bound < 0 {
            (bound + len).max(0)
        } else {
            bound.min(len)
        };
        usize::try_from(index).expect("a clamped bound should be an index of the sequence")
    };
    let start = slice.start.map_or(0, clamp);
    let stop = slice.stop.map_or(len, clamp);
    start..stop.max(start)
}
