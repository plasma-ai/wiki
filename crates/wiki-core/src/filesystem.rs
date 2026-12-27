//! File identity, folder creation and atomic publication.
//!
//! [`write_atomic`] replaces a directory entry. [`write_new`] claims a vacant
//! name. For pages and indexes, `write_managed` keeps the directory open from
//! the last read through publication and cleanup.

use std::fs;
use std::fs::File;
use std::fs::OpenOptions;
use std::fs::Permissions;
use std::io;
use std::io::Write as _;
use std::os::fd::IntoRawFd as _;
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use rustix::fs::Mode;
use rustix::fs::OFlags;
use tempfile::Builder;
use tempfile::NamedTempFile;
use tempfile::PathPersistError;
use tempfile::TempPath;
use wiki_pytext::path;

use crate::context::Context;
use crate::context::Interrupted;

mod managed;

pub(crate) use crate::filesystem::managed::ManagedWrite;
pub(crate) use crate::filesystem::managed::make_managed_folder;
pub(crate) use crate::filesystem::managed::write_managed;

/// Linux follows at most this many symlinks in one lookup, including loops.
pub(crate) const MAX_SYMLINKS: usize = 40;

/// Ordinary file permissions before the process's umask applies.
const NEW_FILE_MODE: u32 = 0o666;

/// Keep replacement bytes private until we know the destination's permissions.
const STAGED_MODE: u32 = 0o600;

/// A file's identity across different names on the same filesystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct FileId {
    device: u64,
    inode: u64,
}

impl FileId {
    pub(crate) fn of(metadata: &fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }

    /// Returns the directory's identity without following a link in its place.
    pub(crate) fn folder(path: &Path) -> Option<Self> {
        let entry = fs::symlink_metadata(path).ok()?;
        entry.is_dir().then(|| Self::of(&entry))
    }
}

/// A failure while staging or publishing a file.
///
/// Errors name the destination for a failed write or close and both paths
/// for a failed publication.
#[derive(Debug, thiserror::Error)]
pub enum WriteAtomicError {
    /// Creating, writing, closing or inspecting a file failed.
    #[error("{}: {error}", path::py_repr(.path))]
    Os {
        /// The path passed to the operation.
        path: PathBuf,
        /// The filesystem error.
        error: io::Error,
    },
    /// Publishing the temporary file failed.
    #[error(
        "{} -> {}: {error}",
        path::py_repr(.from),
        path::py_repr(.to)
    )]
    Replace {
        /// The temporary file.
        from: PathBuf,
        /// The destination.
        to: PathBuf,
        /// The rename or hard link error.
        error: io::Error,
    },
    /// The run was asked to stop before the file was replaced.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

impl WriteAtomicError {
    fn at(path: &Path, error: impl Into<io::Error>) -> Self {
        Self::Os {
            path: path.to_path_buf(),
            error: error.into(),
        }
    }

    fn replace(path: &Path, failed: PathPersistError) -> Self {
        Self::Replace {
            from: failed.path.to_path_buf(),
            to: path.to_path_buf(),
            error: failed.error,
        }
    }
}

/// A failure to create or open a folder.
#[derive(Debug, thiserror::Error)]
#[error("{}: {error}", path::py_repr(.path))]
pub struct MakeFoldersError {
    /// The folder that failed, possibly a parent of the requested folder.
    pub path: PathBuf,
    /// The filesystem error.
    pub error: io::Error,
}

/// Atomically replaces `path` with a file containing `bytes`.
///
/// The temporary file is hidden from wiki walks and closed before the rename.
/// It starts private for a replacement and takes the destination's access
/// permissions just before publication. A symlink supplies its target's
/// permissions and is itself replaced. New files respect the process's umask.
///
/// Readers see complete files even if this process dies. Neither the data nor
/// the directory is synced, so a power loss can leave an empty or partial file.
///
/// # Errors
///
/// Returns [`WriteAtomicError::Os`] if staging the file fails,
/// [`WriteAtomicError::Interrupted`] if cancelled before the rename, or
/// [`WriteAtomicError::Replace`] if the rename fails. An error leaves the
/// destination intact and drops the temporary file.
pub fn write_atomic(
    path: &Path,
    bytes: &[u8],
    context: Context<'_>,
) -> Result<(), WriteAtomicError> {
    write_staged(path, bytes)?.replace(context)
}

/// Writes `bytes` to a vacant `path` and returns whether it claimed the name.
///
/// An exclusive rename or hard link leaves existing entries intact, including
/// dangling symlinks, and returns `false` for an occupied name. On filesystems
/// without either operation, another writer can still claim the name between
/// the final check and an ordinary rename. As with [`write_atomic`], the write
/// is not synced to disk.
///
/// # Errors
///
/// Returns [`WriteAtomicError::Os`] if staging the file fails,
/// [`WriteAtomicError::Interrupted`] if cancelled before publication, or
/// [`WriteAtomicError::Replace`] if publication fails.
pub fn write_new(
    path: &Path,
    bytes: &[u8],
    context: Context<'_>,
) -> Result<bool, WriteAtomicError> {
    write_seed(path, bytes, None, context)
}

/// The identity of a dangling link observed before a write.
///
/// The change time helps distinguish a replacement that reused the inode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LinkIdentity {
    id: FileId,
    ctime: (i64, i64),
}

/// Returns the identity of a symlink at `path` only if already dangling.
pub(crate) fn broken_link(path: &Path) -> Option<LinkIdentity> {
    let entry = fs::symlink_metadata(path).ok()?;
    let dangling = entry.is_symlink()
        && fs::metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
    dangling.then(|| LinkIdentity {
        id: FileId::of(&entry),
        ctime: (entry.ctime(), entry.ctime_nsec()),
    })
}

/// Returns whether the name is still vacant or still holds the same broken link.
pub(crate) fn can_seed(path: &Path, link: Option<LinkIdentity>) -> bool {
    match link {
        None => {
            fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        }
        Some(_) => broken_link(path) == link,
    }
}

/// Writes to a vacant name or over the broken `link` the caller saw. A
/// rename over a link needs a last check of both the link and its target.
pub(crate) fn write_seed(
    path: &Path,
    bytes: &[u8],
    link: Option<LinkIdentity>,
    context: Context<'_>,
) -> Result<bool, WriteAtomicError> {
    let file = temporary_file(path, NEW_FILE_MODE, None)?;
    let staged = write_and_close(file, |file| file.write_all(bytes))
        .map_err(|error| WriteAtomicError::at(path, error))?;
    context.check_interrupt()?;
    if link.is_none() {
        return match staged.persist_noclobber(path) {
            Ok(()) => Ok(true),
            Err(failed) => failed_create(path, failed),
        };
    }
    if !can_seed(path, link) {
        return Ok(false);
    }
    persist(staged, path)?;
    Ok(true)
}

/// Preserves the no-replace guarantee on ordinary write failures.
fn failed_create(path: &Path, failed: PathPersistError) -> Result<bool, WriteAtomicError> {
    match (failed.error.kind(), failed.error.raw_os_error()) {
        (io::ErrorKind::AlreadyExists, _) => return Ok(false),
        // A filesystem without hard links may report EPERM instead of ENOTSUP.
        (io::ErrorKind::Unsupported, _) | (_, Some(libc::EPERM)) => {}
        _ => return Err(WriteAtomicError::replace(path, failed)),
    }
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            persist(failed.path, path)?;
            Ok(true)
        }
        Err(error) => Err(WriteAtomicError::at(path, error)),
    }
}

fn persist(staged: TempPath, path: &Path) -> Result<(), WriteAtomicError> {
    staged
        .persist(path)
        .map_err(|error| WriteAtomicError::replace(path, error))
}

/// A closed temporary file, removed on drop unless [`Staged::replace`] succeeds.
pub(crate) struct Staged {
    destination: PathBuf,
    temporary: TempPath,
    /// The mode after the umask, available only if we staged as a new file.
    new_mode: Option<u32>,
}

/// Stages one replacement so the caller can prepare several before publishing any.
pub(crate) fn write_staged(path: &Path, bytes: &[u8]) -> Result<Staged, WriteAtomicError> {
    write_staged_with(path, |file| file.write_all(bytes))
}

/// Writes a replacement directly to the staged file.
pub(crate) fn write_staged_with(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<Staged, WriteAtomicError> {
    // An inconclusive lookup requires private staging. The final lookup
    // reports any error that persists through the write.
    let (file, new_mode) = match fs::metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let file = temporary_file(path, NEW_FILE_MODE, None)?;
            let mode = mode_of(&file)?;
            (file, Some(mode))
        }
        _ => (temporary_file(path, STAGED_MODE, None)?, None),
    };
    let temporary =
        write_and_close(file, write).map_err(|error| WriteAtomicError::at(path, error))?;
    Ok(Staged {
        destination: path.to_path_buf(),
        temporary,
        new_mode,
    })
}

impl Staged {
    /// Returns the identity the destination will have after replacement.
    pub(crate) fn identity(&self) -> Result<FileId, WriteAtomicError> {
        let entry = fs::symlink_metadata(&self.temporary)
            .map_err(|error| WriteAtomicError::at(&self.temporary, error))?;
        Ok(FileId::of(&entry))
    }

    /// Applies the destination's latest access permissions and publishes the file.
    pub(crate) fn replace(self, context: Context<'_>) -> Result<(), WriteAtomicError> {
        let mode = self.replacement_mode()?;
        fs::set_permissions(&self.temporary, Permissions::from_mode(mode & 0o777))
            .map_err(|error| WriteAtomicError::at(&self.temporary, error))?;
        context.check_interrupt()?;
        persist(self.temporary, &self.destination)
    }

    fn replacement_mode(&self) -> Result<u32, WriteAtomicError> {
        match fs::metadata(&self.destination) {
            Ok(entry) => return Ok(entry.permissions().mode()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(WriteAtomicError::at(&self.destination, error)),
        }
        // If the destination disappeared after private staging, create a
        // temporary file to find the mode a new file gets in this folder.
        match self.new_mode {
            Some(mode) => Ok(mode),
            None => mode_of(&temporary_file(&self.destination, NEW_FILE_MODE, None)?),
        }
    }
}

/// Creates missing parents only after the first attempt fails, so an error
/// names the first folder we could not create.
pub(crate) fn make_folders(folder: &Path) -> Result<(), MakeFoldersError> {
    match (fs::create_dir(folder), folder.parent()) {
        (Err(error), Some(parent)) if error.kind() == io::ErrorKind::NotFound => {
            make_folders(parent)?;
            make_folder(folder)
        }
        (result, _) => check_mkdir(folder, result),
    }
}

/// Creates a single folder, accepting one that already exists.
pub(crate) fn make_folder(folder: &Path) -> Result<(), MakeFoldersError> {
    check_mkdir(folder, fs::create_dir(folder))
}

fn check_mkdir(folder: &Path, result: io::Result<()>) -> Result<(), MakeFoldersError> {
    let Err(error) = result else {
        return Ok(());
    };
    // Some filesystems report a permission error before checking whether
    // the directory already exists. A missing parent still needs attention.
    if error.kind() != io::ErrorKind::NotFound && folder.is_dir() {
        return Ok(());
    }
    Err(MakeFoldersError {
        path: folder.to_path_buf(),
        error,
    })
}

/// Stage under a short hidden name in the same directory. A page can
/// already use the full filename allowance of its filesystem.
fn temporary_file(
    path: &Path,
    mode: u32,
    parent: Option<&OwnedFd>,
) -> Result<NamedTempFile, WriteAtomicError> {
    let folder = path.parent().unwrap_or(Path::new(""));
    Builder::new()
        .prefix(".wiki-")
        // The managed writer owns cleanup through the open directory.
        // TempPath must never follow a replacement link on drop.
        .disable_cleanup(parent.is_some())
        .make_in(folder, |name| {
            let leaf = name.file_name().expect("a temporary file has a name");
            // Never stage in the destination itself, even on a case-insensitive volume.
            if leaf.eq_ignore_ascii_case(path.file_name().unwrap_or_default()) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            if let Some(parent) = parent {
                let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
                let mode = Mode::from_raw_mode(
                    rustix::fs::RawMode::try_from(mode).expect("a file mode fits mode_t"),
                );
                return Ok(File::from(rustix::fs::openat(parent, leaf, flags, mode)?));
            }
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(name)
        })
        .map_err(|error| WriteAtomicError::at(path, error))
}

fn mode_of(file: &NamedTempFile) -> Result<u32, WriteAtomicError> {
    let metadata = file
        .as_file()
        .metadata()
        .map_err(|error| WriteAtomicError::at(file.path(), error))?;
    Ok(metadata.permissions().mode())
}

/// Closes the file even after a failed write, keeping the first error.
fn write_and_close(
    file: NamedTempFile,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<TempPath> {
    let (mut file, staged) = file.into_parts();
    write(&mut file).and(close(file))?;
    Ok(staged)
}

/// Reports delayed write errors that `File` would discard on drop.
#[expect(
    unsafe_code,
    reason = "std drops close errors that must fail the write"
)]
fn close(file: File) -> io::Result<()> {
    let descriptor = file.into_raw_fd();
    // SAFETY: `into_raw_fd` hands over the file's descriptor, which nothing
    // else holds, so it is closed here once.
    let status = unsafe { libc::close(descriptor) };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::sync::atomic::AtomicBool;

    use tempfile::TempDir;
    use test_case::test_case;

    use super::*;

    /// Supplies the error of an exclusive create with real bytes still awaiting publication.
    fn failed(folder: &Path, code: i32) -> io::Result<PathPersistError> {
        let mut staged = NamedTempFile::new_in(folder)?;
        staged.write_all(b"pending")?;
        Ok(PathPersistError {
            path: staged.into_temp_path(),
            error: io::Error::from_raw_os_error(code),
        })
    }

    /// Checks that the fallback rechecks both files and dangling links before renaming.
    #[test_case(libc::ENOTSUP; "unsupported")]
    #[test_case(libc::EPERM; "hard links denied")]
    fn a_fallback_rename_needs_a_free_name(code: i32) -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let file = top.path().join("page.md");
        File::create(&file)?.write_all(b"claimed")?;
        assert!(!failed_create(&file, failed(top.path(), code)?)?);
        assert_eq!(fs::read(&file)?, b"claimed");

        fs::remove_file(&file)?;
        symlink("missing", &file)?;
        assert!(!failed_create(&file, failed(top.path(), code)?)?);
        assert_eq!(fs::read_link(&file)?, Path::new("missing"));

        fs::remove_file(&file)?;
        assert!(failed_create(&file, failed(top.path(), code)?)?);
        assert_eq!(fs::read(&file)?, b"pending");
        assert_eq!(fs::read_dir(top.path())?.count(), 1);
        Ok(())
    }

    /// Checks that real I/O failures and lost parents name the destination and discard the stage.
    #[test_case(libc::EIO, "page.md", libc::EIO; "no fallback after an I/O error")]
    #[test_case(libc::ENOTSUP, "gone/page.md", libc::ENOENT; "rename into a missing folder")]
    #[test_case(libc::ENOTSUP, "file/page.md", libc::ENOTDIR; "lookup through a file")]
    fn a_failed_create_never_lands(code: i32, name: &str, expected: i32) -> anyhow::Result<()> {
        let top = TempDir::new()?;
        File::create(top.path().join("file"))?;
        let target = top.path().join(name);
        let failure =
            failed_create(&target, failed(top.path(), code)?).expect_err("creation should fail");
        let (path, error) = match failure {
            WriteAtomicError::Os { path, error } => (path, error),
            WriteAtomicError::Replace { to, error, .. } => (to, error),
            WriteAtomicError::Interrupted(error) => return Err(error.into()),
        };
        assert_eq!(path, target);
        assert_eq!(error.raw_os_error(), Some(expected));
        assert_eq!(fs::read_dir(top.path())?.count(), 1);
        Ok(())
    }

    /// Checks that the new bytes stay private until the writer takes the latest destination mode.
    #[test_case(true; "the original disappears")]
    #[test_case(false; "the owner changes permissions")]
    fn a_replacement_takes_its_mode_at_publication(removed: bool) -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let file = top.path().join("page.md");
        let mut original = File::create(&file)?;
        original.write_all(b"original")?;
        original.set_permissions(Permissions::from_mode(0o644))?;

        let staged = write_staged(&file, b"private")?;
        assert_eq!(fs::read(&file)?, b"original");
        assert_eq!(fs::metadata(&staged.temporary)?.mode() & 0o077, 0);
        let expected = if removed {
            fs::remove_file(&file)?;
            File::create(top.path().join("reference"))?
                .metadata()?
                .mode()
                & 0o777
        } else {
            original.set_permissions(Permissions::from_mode(0o440))?;
            0o440
        };

        let stopped = AtomicBool::new(false);
        staged.replace(Context::new(&stopped))?;
        assert_eq!(fs::metadata(&file)?.mode() & 0o777, expected);
        assert_eq!(fs::read(&file)?, b"private");
        assert_eq!(
            fs::read_dir(top.path())?.count(),
            if removed { 2 } else { 1 }
        );
        Ok(())
    }

    /// Checks that two pending replacements can each publish their own bytes.
    #[test]
    fn overlapping_saves_keep_their_contents_separate() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let target = top.path().join("page.md");
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);

        let pending = write_staged(&target, b"first")?;
        write_atomic(&target, b"second", context)?;
        assert_eq!(fs::read(&target)?, b"second");
        pending.replace(context)?;
        assert_eq!(fs::read(&target)?, b"first");
        assert_eq!(fs::read_dir(top.path())?.count(), 1);
        Ok(())
    }

    /// Checks that only recursive creation makes parents and neither call replaces a file.
    #[test]
    fn creating_folders_respects_existing_entries() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let folder = top.path().join("a/b/c");
        let failure = make_folder(&folder).expect_err("missing parents");
        assert_eq!(failure.path, folder);
        assert_eq!(failure.error.kind(), io::ErrorKind::NotFound);
        make_folders(&folder)?;
        make_folder(&folder)?;
        make_folders(&folder)?;
        let file = folder.join("file");
        File::create(&file)?.write_all(b"claimed")?;
        for made in [make_folder(&file), make_folders(&file)] {
            let failure = made.expect_err("a file occupies the name");
            assert_eq!(failure.path, file);
            assert_eq!(failure.error.kind(), io::ErrorKind::AlreadyExists);
        }
        assert_eq!(fs::read(file)?, b"claimed");
        Ok(())
    }

    /// Checks that recursive creation names the first parent it could not create.
    #[test]
    fn a_denied_parent_is_named_instead_of_the_leaf() -> anyhow::Result<()> {
        if rustix::process::geteuid().is_root() {
            return Ok(());
        }
        let top = TempDir::new()?;
        let folder = top.path();
        let permissions = fs::metadata(folder)?.permissions();
        fs::set_permissions(folder, Permissions::from_mode(0o555))?;
        let result = make_folders(&folder.join("missing/page"));
        fs::set_permissions(folder, permissions)?;
        let failure = result.expect_err("the parent cannot be created");
        assert_eq!(failure.path, folder.join("missing"));
        assert_eq!(failure.error.kind(), io::ErrorKind::PermissionDenied);
        Ok(())
    }
}
