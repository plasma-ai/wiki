//! File opens for managed pages, resolved aliases and other inputs.
//!
//! Managed paths reject links at every component. All reads check the
//! file type on the open handle, even when the walk saw a regular file.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::io::Read as _;
use std::os::fd::AsFd as _;
use std::os::fd::BorrowedFd;
use std::os::fd::OwnedFd;
use std::path::Path;
#[cfg(any(target_os = "linux", all(target_os = "macos", target_arch = "aarch64")))]
use std::path::PathBuf;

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

use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::walk::INDEX;

/// Opening a FIFO must not wait for a writer. The flag does not affect
/// reads from a regular file.
const READ_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

/// Maximum capacity retained per worker. A larger file can still be read
/// without setting the memory cost for the rest of the walk.
const MAX_REUSED_BYTES: usize = 256 * 1024;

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
pub(super) fn read_page(root: &Path, relative: &Path) -> Result<Vec<u8>, ReadError> {
    let mut buffer = ReadBuffer::default();
    buffer.read_page(root, relative)?;
    Ok(buffer.bytes)
}

/// Reads through the same open parent that the writer will use.
pub(super) fn read_page_at(
    root: &Path,
    relative: &Path,
    parent: &OwnedFd,
) -> Result<Vec<u8>, ReadError> {
    let mut buffer = ReadBuffer::default();
    buffer.read_regular(root, relative, open_page_at(parent, relative))?;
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
    /// Borrows decoded text until the next read unless line endings need
    /// normalizing.
    pub(crate) fn read_text(
        &mut self,
        root: &Path,
        relative: &RelativePath,
    ) -> Result<Cow<'_, str>, ReadError> {
        self.read_page(root, Path::new(relative.as_str()))?;
        codec::read_text(&self.bytes).map_err(|error| ReadError::decode(relative, &error))
    }

    /// Explicit reads resolve aliases first. A link found here could redirect
    /// the read after the containment check.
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

    /// Checks and reads the same handle so a rename can't change the file
    /// between the two operations.
    fn read_regular(
        &mut self,
        root: &Path,
        relative: &Path,
        opened: rustix::io::Result<OwnedFd>,
    ) -> Result<(), ReadError> {
        if self.bytes.capacity() > MAX_REUSED_BYTES {
            self.bytes = Vec::new();
        } else {
            self.bytes.clear();
        }
        let failed = |error: io::Error| {
            if relative.ends_with(INDEX) && error.raw_os_error() == Some(libc::ELOOP) {
                ReadError::IndexLink {
                    path: relative.to_path_buf(),
                }
            } else {
                ReadError::Os {
                    path: root.join(relative),
                    error,
                }
            }
        };
        let mut file = File::from(opened.map_err(|error| failed(error.into()))?);
        if !file.metadata().map_err(failed)?.is_file() {
            return Err(ReadError::NotFile {
                path: relative.to_path_buf(),
            });
        }
        // File's fallible reservation reports an oversized file as a read error.
        file.read_to_end(&mut self.bytes).map_err(failed)?;
        Ok(())
    }
}

/// Reads settings, a cache or a merge input. Only an index rejects a final link.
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
