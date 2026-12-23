//! The reads of a wiki's files, as v1's `Wiki` reads them (`_read_text`,
//! `_has_crlf` and `_current_text`): text as UTF-8 with every line end
//! written as `\n`, and raw bytes for checking line endings and recording
//! source offsets. The `read` operation returns a whole entry or a slice of
//! its body. A batch may also request physical line ranges.
//!
//! A file is named by its path below the wiki's root, as v1's walk spells
//! it. A message names the file so, and a plan's staged text is found under
//! that spelling.
//!
//! Every read uses `READ_FLAGS` and passes the open handle to
//! `ReadBuffer::read_regular`, which refuses a file that is not regular,
//! such as a FIFO standing as an index or raced into a page's place.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::io::Read as _;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::ops::RangeInclusive;
use std::os::fd::AsFd as _;
use std::os::fd::BorrowedFd;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::str;
use std::sync::LazyLock;

use rustix::fs::AtFlags;
use rustix::fs::CWD;
use rustix::fs::FileType;
use rustix::fs::Mode;
use rustix::fs::OFlags;
use rustix::fs::open;
use rustix::fs::openat;
use rustix::fs::statat;
use rustix::io::Errno;
use wiki_pytext::codec;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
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
use crate::walk::INDEX;
use crate::walk::Listing;

/// Opening a FIFO must not wait for a writer. The flag does not affect
/// reads from a regular file.
const READ_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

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
    /// Physical lines returned for a range request, empty past the last line.
    pub lines: Option<RangeInclusive<usize>>,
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
        path::diagnostic(.path)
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

from_interruptible!(ReadEntryError, ResolveNameError, Resolve);

/// The failure of a read of a wiki's file.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// The file holds bytes that are not UTF-8, as v1's `PageDecodeError`
    /// words it.
    #[error(
        "{}: not valid UTF-8 at byte {start}; re-save the file as UTF-8",
        path::diagnostic(.path.as_str())
    )]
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

/// Reads the file `relative` below the wiki's root `root` as v1's
/// `_read_text` does: as UTF-8, with each `\r\n` and each other `\r` written
/// as `\n`.
///
/// # Errors
///
/// Returns [`ReadError::Decode`], which names the file, for bytes that are
/// not UTF-8, [`ReadError::NotFile`] for a file that is not regular,
/// [`ReadError::IndexLink`] for a symlink at a managed index, and
/// [`ReadError::Os`] where the file cannot be read, a file that is gone
/// among them.
pub fn read_text(root: &Path, relative: &RelativePath) -> Result<String, ReadError> {
    let bytes = read_bytes(root, relative)?;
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
/// Returns [`ReadError::NotFile`] for a file that is not regular,
/// [`ReadError::IndexLink`] for a symlink at a managed index, and
/// [`ReadError::Os`] where the file is there and cannot be read.
pub fn has_crlf(root: &Path, relative: &RelativePath) -> Result<bool, ReadError> {
    match read_bytes(root, relative) {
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
/// [`ReadError::NotFile`] for a file that is not regular,
/// [`ReadError::IndexLink`] for a symlink at a managed index, and
/// [`ReadError::Os`] for a file there that cannot be read.
pub(crate) fn read_source(root: &Path, relative: &RelativePath) -> Result<Source, ReadError> {
    source(relative, read_bytes(root, relative))
}

/// Reads the source through the folder the caller will write into.
pub(crate) fn read_source_at(
    root: &Path,
    relative: &RelativePath,
    parent: &OwnedFd,
) -> Result<Source, ReadError> {
    let mut buffer = ReadBuffer::default();
    let path = Path::new(relative.as_str());
    let read = buffer.read_regular(root, path, open_page_at(parent, path));
    source(relative, read.map(|()| buffer.bytes))
}

/// Decodes the baseline for a plan or a write, keeping a missing file distinct from an empty one.
fn source(relative: &RelativePath, read: Result<Vec<u8>, ReadError>) -> Result<Source, ReadError> {
    let bytes = match read {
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

/// Reads entries in request order, sharing one listing and reading each
/// resolved file once. A physical line range includes frontmatter.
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
    // Keep a file's text only until its last request, even when several
    // names resolve to it. A batch taking one excerpt from each page
    // only needs to hold one whole page at a time.
    let mut files = HashMap::new();
    let mut plan = Vec::with_capacity(requests.len());
    for (index, request) in requests.iter().enumerate() {
        let run = name::resolve_path(listing, request.name, context);
        let failed = run.result.is_err();
        if let Ok(path) = &run.result {
            files.insert(path.clone(), (index, None));
        }
        plan.push((run, request.range));
        if failed || context.check_interrupt().is_err() {
            break;
        }
    }
    // Deliver each resolution's warnings and errors in order with its read.
    let mut notices = Vec::new();
    let result = plan
        .into_iter()
        .enumerate()
        .map(|(index, (run, range))| {
            context.check_interrupt()?;
            notices.extend(run.notices);
            let path = run.result?;
            let relative = name::relpath(listing.root(), &path);
            let shown = path::py_display(Path::new(relative));
            let (last, cached) = files
                .get_mut(&path)
                .expect("the plan should include every resolved file");
            let content = match cached.take() {
                Some(content) => content,
                None => read_entry(listing.root(), &path, None, context)?,
            };
            let content = if index == *last {
                Cow::Owned(content)
            } else {
                Cow::Borrowed(cached.insert(content).as_str())
            };
            let (text, lines) = match range {
                Some(range) => {
                    let (text, lines) = slice_physical_lines(&content, range);
                    (text, Some(lines))
                }
                None => (content.into_owned(), None),
            };
            Ok(ReadResult {
                path: shown,
                text,
                lines,
            })
        })
        .collect();
    Run { result, notices }
}

/// Takes physical lines without a trailing line terminator, stopping at
/// the requested end or the last line of the file, whichever comes first.
fn slice_physical_lines(content: &str, range: SourceLines) -> (String, RangeInclusive<usize>) {
    let first = range.first.get();
    let mut last = first - 1;
    let mut text = String::new();
    for line in text::split_lines(content)
        .take(range.last.get())
        .skip(first - 1)
    {
        if last >= first {
            text.push('\n');
        }
        text.push_str(line);
        last += 1;
    }
    (text, first..=last)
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
    // which a managed name cannot be, is read by its bytes, as v1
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
    let bytes = read_page(root, relative)?;
    codec::read_text(&bytes)
        .map(|text| text.into_owned())
        .map_err(|error| ReadEntryError::UndecodedName {
            path: relative.to_path_buf(),
            start: error.start(),
        })
}

/// Opens the parent of a validated file path below the resolved wiki root.
/// Each step holds the folder until the next open, so replacing a folder
/// with a symlink cannot redirect the remaining steps.
///
/// # Errors
///
/// Returns the first error opening the root or a folder below it.
pub(crate) fn open_parent(root: &Path, relative: &Path) -> io::Result<OwnedFd> {
    let mut folder = open_folder(CWD, root.as_os_str())?;
    let parent = relative
        .parent()
        .expect("a file below the root should have a parent");
    for part in parent {
        folder = open_folder(folder.as_fd(), part)?;
    }
    Ok(folder)
}

/// Opens the resolved root or one component below an already open folder.
pub(crate) fn open_folder(at: BorrowedFd<'_>, name: &OsStr) -> rustix::io::Result<OwnedFd> {
    // Traversal needs search permission alone where the platform supports it.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let access = OFlags::PATH;
    #[cfg(target_vendor = "apple")]
    let access = OFlags::from_bits_retain(libc::O_SEARCH.cast_unsigned());
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    let access = OFlags::RDONLY;
    let flags = access | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match openat(at, name, flags, Mode::empty()) {
        // Some systems report ENOTDIR where O_NOFOLLOW met a link.
        // A writer skips a link but must still report a regular file.
        Err(Errno::NOTDIR)
            if statat(at, name, AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode) == FileType::Symlink) =>
        {
            Err(Errno::LOOP)
        }
        result => result,
    }
}

/// Opens a managed file through a directory already checked for links.
fn open_page_at(parent: &OwnedFd, relative: &Path) -> rustix::io::Result<OwnedFd> {
    let name = relative
        .file_name()
        .expect("a file below the root should have a name");
    openat(parent, name, READ_FLAGS | OFlags::NOFOLLOW, Mode::empty())
}

/// Reads the original bytes of a managed file, preserving line endings for
/// callers that report byte offsets into the source.
pub(crate) fn read_bytes(root: &Path, relative: &RelativePath) -> Result<Vec<u8>, ReadError> {
    read_page(root, Path::new(relative.as_str()))
}

/// Reads a walked file or the resolved target of an explicit read.
fn read_page(root: &Path, relative: &Path) -> Result<Vec<u8>, ReadError> {
    let mut buffer = ReadBuffer::default();
    buffer.read_page(root, relative)?;
    Ok(buffer.bytes)
}

/// The path and bytes a worker reuses across reads.
#[derive(Debug, Default)]
pub(crate) struct ReadBuffer {
    #[cfg(any(target_os = "linux", all(target_os = "macos", target_arch = "aarch64")))]
    path: PathBuf,
    bytes: Vec<u8>,
}

impl ReadBuffer {
    /// Reads a file as [`read_text`] does, borrowing its text until the next
    /// read unless its line ends need normalizing.
    pub(crate) fn read_text(
        &mut self,
        root: &Path,
        relative: &RelativePath,
    ) -> Result<Cow<'_, str>, ReadError> {
        self.read_page(root, Path::new(relative.as_str()))?;
        codec::read_text(&self.bytes).map_err(|error| ReadError::Decode {
            path: relative.clone(),
            start: error.start(),
        })
    }

    /// Explicit reads resolve aliases before coming here. A link anywhere
    /// on a managed path now belongs to a different entry.
    fn read_page(&mut self, root: &Path, relative: &Path) -> Result<(), ReadError> {
        if relative.as_os_str().is_empty() {
            return Err(ReadError::NotFile {
                path: relative.to_path_buf(),
            });
        }
        // Let the kernel check every component in one open. Holding a parent
        // between reads could keep reading a folder after its replacement.
        // Intel Macs can run systems older than macOS 11's O_NOFOLLOW_ANY.
        #[cfg(any(target_os = "linux", all(target_os = "macos", target_arch = "aarch64")))]
        {
            self.path.clear();
            self.path.push(root);
            self.path.push(relative);
            #[cfg(target_os = "linux")]
            let opened = rustix::fs::openat2(
                CWD,
                &self.path,
                READ_FLAGS,
                Mode::empty(),
                rustix::fs::ResolveFlags::NO_SYMLINKS,
            );
            #[cfg(target_os = "macos")]
            let opened = open(&self.path, READ_FLAGS | OFlags::NOFOLLOW_ANY, Mode::empty());
            match opened {
                // Walk by hand on older or restricted kernels, for long paths
                // and to distinguish a linked index from a linked ancestor.
                Err(Errno::NOSYS | Errno::PERM | Errno::NAMETOOLONG | Errno::LOOP) => {}
                file => return self.read_regular(root, relative, file),
            }
        }
        let parent = open_parent(root, relative).map_err(|error| ReadError::Os {
            path: root.join(relative),
            error,
        })?;
        self.read_regular(root, relative, open_page_at(&parent, relative))
    }

    /// Checks and reads the same open handle, which no later swap of the
    /// file's name changes.
    fn read_regular(
        &mut self,
        root: &Path,
        relative: &Path,
        opened: rustix::io::Result<OwnedFd>,
    ) -> Result<(), ReadError> {
        // A single large file should not set the buffer size for the rest
        // of the walk.
        const MAX_REUSED_BYTES: usize = 256 * 1024;
        if self.bytes.capacity() > MAX_REUSED_BYTES {
            self.bytes = Vec::new();
        } else {
            self.bytes.clear();
        }
        let read = || -> io::Result<bool> {
            let mut file = File::from(opened?);
            if !file.metadata()?.is_file() {
                return Ok(false);
            }
            // The read reserves the file's size with a reservation that can
            // fail, so a size past what memory holds fails the read, not the
            // process.
            file.read_to_end(&mut self.bytes)?;
            Ok(true)
        };
        match read() {
            Ok(true) => Ok(()),
            Ok(false) => Err(ReadError::NotFile {
                path: relative.to_path_buf(),
            }),
            Err(error)
                if relative.ends_with(INDEX) && error.raw_os_error() == Some(libc::ELOOP) =>
            {
                Err(ReadError::IndexLink {
                    path: relative.to_path_buf(),
                })
            }
            Err(error) => Err(ReadError::Os {
                path: root.join(relative),
                error,
            }),
        }
    }
}

/// Reads settings, a cache file or a merge input, where links are allowed.
///
/// # Errors
///
/// Returns [`ReadError::NotFile`] for a file that is not regular,
/// [`ReadError::IndexLink`] for a symlink at a managed index, and
/// [`ReadError::Os`] where the file cannot be opened or read, a file that
/// is gone and one larger than memory holds among them.
pub(crate) fn read_regular(root: &Path, relative: &Path) -> Result<Vec<u8>, ReadError> {
    let mut buffer = ReadBuffer::default();
    let mut flags = READ_FLAGS;
    if relative.ends_with(INDEX) {
        flags |= OFlags::NOFOLLOW;
    }
    let opened = open(root.join(relative), flags, Mode::empty());
    buffer.read_regular(root, relative, opened)?;
    Ok(buffer.bytes)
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
