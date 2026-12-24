//! The ways the engine writes a file of a wiki, whole or not at all, as v1's
//! `wiki.util.filesystem` writes one: over the file at its name
//! (`write_atomic`), or only where no entry holds the name (`write_new`); and
//! the folders such a file needs, made as Python's `Path.mkdir` makes them
//! with `exist_ok` set, with or without `parents`.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::fs::File;
use std::fs::OpenOptions;
use std::fs::Permissions;
use std::io;
use std::io::Write as _;
use std::os::fd::AsFd as _;
use std::os::fd::IntoRawFd as _;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use rustix::fs::AtFlags;
use rustix::fs::FileType;
use rustix::fs::Mode;
use rustix::fs::OFlags;
use rustix::fs::statat;
use rustix::fs::unlinkat;
use rustix::io::Errno;
use tempfile::Builder;
use tempfile::NamedTempFile;
use tempfile::PathPersistError;
use tempfile::TempPath;
use wiki_pytext::codec;
use wiki_pytext::path;

use crate::context::Context;
use crate::context::Interrupted;

/// The mode a new file is made with, less the process's umask, as Python
/// makes one.
const NEW_FILE_MODE: u32 = 0o666;

/// The mode the temporary file of a file that is there is made with, less
/// the process's umask, as v1 makes one: no other user reads the file's
/// new text before it takes the mode the file keeps.
const STAGED_MODE: u32 = 0o600;

/// The random characters of a temporary file's name, as many as v1 gives
/// it.
const RANDOM_CHARACTERS: usize = 8;

/// The failure of [`write_atomic`], each step's as Python's `OSError` of
/// that step words it: with the one file its call names, with none, or with
/// both files of the rename.
#[derive(Debug, thiserror::Error)]
pub enum WriteAtomicError {
    /// The temporary file cannot be made or given its mode, which names the
    /// temporary file, or the file cannot be asked for its mode, which
    /// names the file.
    #[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
    Os {
        /// The file the failed call names.
        path: PathBuf,
        /// The error of the step that failed.
        error: io::Error,
    },
    /// The bytes cannot be written to the temporary file, or the file
    /// cannot be closed.
    #[error("{}", codec::os_error_text(.error))]
    Write {
        /// The error of the write.
        error: io::Error,
    },
    /// The temporary file cannot take the place of the file.
    #[error(
        "{}: {} -> {}",
        codec::os_error_text(.error),
        path::py_repr(.from),
        path::py_repr(.to)
    )]
    Replace {
        /// The temporary file.
        from: PathBuf,
        /// The file.
        to: PathBuf,
        /// The error of the rename.
        error: io::Error,
    },
    /// The run was asked to stop before the file was replaced.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// The failure of `make_folders` and `make_folder`, as Python's `OSError`
/// of the `mkdir` that fails words it: with the folder it names, which may
/// be one above the folder asked for.
#[derive(Debug, thiserror::Error)]
#[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
pub struct MakeFoldersError {
    /// The folder whose making failed.
    pub path: PathBuf,
    /// The error of the `mkdir`.
    pub error: io::Error,
}

/// Writes `bytes` to the file `path` as v1's `write_atomic` does: to a
/// temporary file in the same folder, which then takes the file's place, so
/// a reader sees the old file or the new one and never a part of either.
///
/// The temporary file's name opens with a dot and the file's name, so a walk
/// of the wiki passes it by. Where the file is there, the temporary file is
/// made under mode 0600, less the umask, as v1 makes one, so no other user
/// reads the new text before it takes the file's mode. Where the file is not
/// there, it is made under the mode a new file is made with, the mode it
/// keeps, so it shows no other user more than the new file does. It is
/// closed before it takes its last mode and the file's place, as v1 closes
/// it, so a failure the system reports only at the close, as a network file
/// system may, leaves the file as it was. Whatever step fails, and where
/// `context` asks the run to stop before the file is replaced, the temporary
/// file is removed and the file is left as it was.
///
/// Nothing is synced to the disk, as v1 syncs nothing: a process that dies
/// at any step leaves the old file or the new one, but a system that stops
/// before the disk holds the new bytes, as at a power loss, can leave the
/// file empty or cut short, for its reader to take as damaged. A file that
/// is a link is replaced by a plain file, which takes the mode of the file
/// the link led to, as v1 replaces it.
///
/// # Errors
///
/// Returns the failure of the step that fails, each described at
/// [`WriteAtomicError`], and [`WriteAtomicError::Interrupted`] where the run
/// is asked to stop.
pub fn write_atomic(
    path: &Path,
    bytes: &[u8],
    context: Context<'_>,
) -> Result<(), WriteAtomicError> {
    write_staged(path, bytes)?.replace(context)
}

/// Writes `bytes` to the new file `path`, a name no entry may hold yet, and
/// returns whether it was written: `false` where an entry holds the name,
/// which is left as it was.
///
/// Publish the staged file by an exclusive rename or a hard link. Either
/// operation leaves an existing name alone, even a dangling symlink. Where
/// neither is supported, a last check before an ordinary rename narrows the
/// window for another writer but cannot close it.
///
/// # Errors
///
/// Returns the failure of the step that fails, each described at
/// [`WriteAtomicError`], and [`WriteAtomicError::Interrupted`] where the run
/// is asked to stop before the file takes its place.
pub fn write_new(
    path: &Path,
    bytes: &[u8],
    context: Context<'_>,
) -> Result<bool, WriteAtomicError> {
    write_seed(path, bytes, None, context)
}

/// Publishes a page or index through the directory held across its last
/// read. A path-based temporary file could follow a replacement symlink
/// during staging, publication or cleanup. Only leaf names go to the
/// filesystem here. The full paths are for diagnostics.
///
/// Returns false if a new name was taken or a regular file disappeared or
/// changed type before replacement.
pub(crate) fn write_managed(
    parent: &OwnedFd,
    path: &Path,
    bytes: &[u8],
    creating: bool,
    context: Context<'_>,
) -> Result<bool, WriteAtomicError> {
    let folder = path.parent().expect("a managed file has a parent");
    let name = path.file_name().expect("a managed file has a name");
    let mode = if creating { NEW_FILE_MODE } else { STAGED_MODE };
    let (file, staged) = make_at(folder, &prefix_of(path), mode, Some(parent))?.into_parts();
    let temp = staged.file_name().expect("a temporary file has a name");
    let mut pending = Pending {
        parent,
        name: temp,
        remove: true,
    };
    (&file)
        .write_all(bytes)
        .map_err(|error| WriteAtomicError::Write { error })?;
    if !creating {
        let mode = match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(entry) if FileType::from_raw_mode(entry.st_mode) == FileType::RegularFile => {
                Mode::from_raw_mode(entry.st_mode & 0o777)
            }
            Ok(_) | Err(Errno::NOENT) => return Ok(false),
            Err(error) => return Err(naming(path)(error.into())),
        };
        rustix::fs::fchmod(&file, mode).map_err(|error| naming(&staged)(error.into()))?;
    }
    close(file).map_err(|error| WriteAtomicError::Write { error })?;
    context.check_interrupt()?;
    let failed = |error: Errno| WriteAtomicError::Replace {
        from: staged.to_path_buf(),
        to: path.to_path_buf(),
        error: error.into(),
    };
    pending.publish(name, creating).map_err(failed)
}

/// Removes an unpublished name through the folder in which it was created.
struct Pending<'a> {
    parent: &'a OwnedFd,
    name: &'a OsStr,
    remove: bool,
}

impl Pending<'_> {
    /// A new name must be claimed exclusively if the filesystem permits it.
    fn publish(&mut self, name: &OsStr, creating: bool) -> rustix::io::Result<bool> {
        if creating {
            #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
            match rustix::fs::renameat_with(
                self.parent,
                self.name,
                self.parent,
                name,
                rustix::fs::RenameFlags::NOREPLACE,
            ) {
                Ok(()) => {
                    self.remove = false;
                    return Ok(true);
                }
                Err(Errno::EXIST) => return Ok(false),
                Err(Errno::NOSYS | Errno::INVAL | Errno::NOTSUP) => {}
                Err(error) => return Err(error),
            }
            return self.link(name);
        }
        self.rename(name)
    }

    /// A successful rename consumes the temporary name.
    fn rename(&mut self, name: &OsStr) -> rustix::io::Result<bool> {
        rustix::fs::renameat(self.parent, self.name, self.parent, name)?;
        self.remove = false;
        Ok(true)
    }

    /// A hard link leaves the temporary name to be removed on return.
    fn link(&mut self, name: &OsStr) -> rustix::io::Result<bool> {
        match rustix::fs::linkat(self.parent, self.name, self.parent, name, AtFlags::empty()) {
            Ok(()) => Ok(true),
            Err(Errno::EXIST) => Ok(false),
            Err(Errno::NOTSUP | Errno::PERM) => self.rename_if_free(name),
            Err(error) => Err(error),
        }
    }

    /// On volumes without hard links, recheck the name just before the rename.
    fn rename_if_free(&mut self, name: &OsStr) -> rustix::io::Result<bool> {
        match statat(self.parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(false),
            Err(Errno::NOENT) => self.rename(name),
            Err(error) => Err(error),
        }
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if self.remove {
            let _ = unlinkat(self.parent, self.name, AtFlags::empty());
        }
    }
}

/// The device, inode and change time of a link the run may replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LinkIdentity(u64, u64, i64, i64);

/// Returns the identity of a symlink at `path` only if already dangling.
pub(crate) fn broken_link(path: &Path) -> Option<LinkIdentity> {
    let entry = fs::symlink_metadata(path).ok()?;
    if entry.is_symlink()
        && fs::metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    {
        return Some(LinkIdentity(
            entry.dev(),
            entry.ino(),
            entry.ctime(),
            entry.ctime_nsec(),
        ));
    }
    None
}

/// Returns whether a vacant name or a broken link still stands as probed.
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
    let folder = path.parent().unwrap_or(Path::new(""));
    let prefix = prefix_of(path);
    let (file, staged) = make(folder, &prefix, NEW_FILE_MODE)?.into_parts();
    let written = (&file).write_all(bytes).and(close(file));
    written.map_err(|error| WriteAtomicError::Write { error })?;
    context.check_interrupt()?;
    if link.is_some() {
        if !can_seed(path, link) {
            return Ok(false);
        }
        staged
            .persist(path)
            .map_err(|error| replace_error(path, error))?;
        return Ok(true);
    }
    match staged.persist_noclobber(path) {
        Ok(()) => Ok(true),
        Err(failed) => failed_create(path, failed),
    }
}

/// Preserve the no-replace guarantee on ordinary write failures. Only file
/// systems that lack these operations need the check followed by a rename.
/// A file system without hard links may report EPERM instead of ENOTSUP.
fn failed_create(path: &Path, failed: PathPersistError) -> Result<bool, WriteAtomicError> {
    if failed.error.kind() == io::ErrorKind::AlreadyExists {
        return Ok(false);
    }
    if failed.error.kind() != io::ErrorKind::Unsupported
        && failed.error.raw_os_error() != Some(libc::EPERM)
    {
        return Err(replace_error(path, failed));
    }
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            failed
                .path
                .persist(path)
                .map_err(|error| replace_error(path, error))?;
            Ok(true)
        }
        Err(error) => Err(naming(path)(error)),
    }
}

/// Report both paths when the staged file cannot take its place.
fn replace_error(path: &Path, failed: PathPersistError) -> WriteAtomicError {
    WriteAtomicError::Replace {
        from: failed.path.to_path_buf(),
        to: path.to_path_buf(),
        error: failed.error,
    }
}

/// The new bytes of a file, written to its temporary file by
/// [`write_staged`], which takes the file's place at [`Staged::replace`] and
/// is removed where it is dropped before.
pub(crate) struct Staged {
    /// The file whose place the temporary file takes.
    path: PathBuf,
    /// The name the temporary file opens with.
    prefix: OsString,
    /// The temporary file, removed when it is dropped.
    staged: TempPath,
    /// The mode the temporary file was made under, where that is a new
    /// file's.
    created: Option<u32>,
}

/// Writes `bytes` to the temporary file of a write to the file `path`, the
/// first half of [`write_atomic`], so that several files can be written
/// before any takes its file's place.
///
/// # Errors
///
/// Returns the failure of the step that fails, each described at
/// [`WriteAtomicError`]; the temporary file is then removed.
pub(crate) fn write_staged(path: &Path, bytes: &[u8]) -> Result<Staged, WriteAtomicError> {
    let folder = path.parent().unwrap_or(Path::new(""));
    let prefix = prefix_of(path);
    // The guard removes the temporary file when it is dropped, on every
    // path that leaves before the rename.
    let (staged, created) = stage(path, folder, &prefix)?;
    let (file, staged) = staged.into_parts();
    // The file is closed whether or not the write fails, and the write's
    // failure is the one reported.
    let written = (&file).write_all(bytes).and(close(file));
    written.map_err(|error| WriteAtomicError::Write { error })?;
    Ok(Staged {
        path: path.to_path_buf(),
        prefix,
        staged,
        created,
    })
}

impl Staged {
    /// The device and inode the destination will have after replacement.
    pub(crate) fn identity(&self) -> Result<(u64, u64), WriteAtomicError> {
        let entry = fs::symlink_metadata(&self.staged).map_err(naming(&self.staged))?;
        Ok((entry.dev(), entry.ino()))
    }

    /// Gives the temporary file the mode the file keeps, and puts it in
    /// the file's place, the second half of [`write_atomic`].
    ///
    /// # Errors
    ///
    /// Returns the failure of the step that fails, each described at
    /// [`WriteAtomicError`], and [`WriteAtomicError::Interrupted`] where the
    /// run is asked to stop; the temporary file is then removed.
    pub(crate) fn replace(self, context: Context<'_>) -> Result<(), WriteAtomicError> {
        let Self {
            path,
            prefix,
            staged,
            created,
        } = self;
        let folder = path.parent().unwrap_or(Path::new(""));
        // The file's own mode is kept, and a new file takes a new file's.
        let mode = kept_mode(&path, folder, &prefix, created)?;
        fs::set_permissions(&staged, Permissions::from_mode(mode & 0o777))
            .map_err(naming(&staged))?;
        context.check_interrupt()?;
        staged
            .persist(&path)
            .map_err(|error| replace_error(&path, error))
    }
}

/// Makes a single section and opens it without following a replacement
/// symlink at the section or any of its ancestors.
pub(crate) fn make_managed_folder(root: &Path, folder: &Path) -> Result<OwnedFd, MakeFoldersError> {
    let failed = |error| MakeFoldersError {
        path: root.join(folder),
        error,
    };
    let parent = crate::read::open_parent(root, folder).map_err(failed)?;
    let name = folder.file_name().expect("a section has a name");
    match rustix::fs::mkdirat(&parent, name, Mode::from_raw_mode(0o777)) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(error) => return Err(failed(error.into())),
    }
    crate::read::open_folder(parent.as_fd(), name).map_err(|error| failed(error.into()))
}

/// Makes the folder `folder` and every folder above it that is missing, as
/// Python's `Path.mkdir` with `parents` and `exist_ok` set makes them: a
/// folder that is there, or that another process makes meanwhile, is no
/// failure.
///
/// The folder is made first, and only where a folder above it is missing
/// is that one made, and then the folder again, so the failure names the
/// folder whose making failed, as Python names it.
///
/// # Errors
///
/// Returns [`MakeFoldersError`] where a folder cannot be made and is no
/// folder after the attempt, such as one in a folder this process cannot
/// write or whose name a file holds.
pub(crate) fn make_folders(folder: &Path) -> Result<(), MakeFoldersError> {
    let made = match (fs::create_dir(folder), folder.parent()) {
        (Err(error), Some(parent)) if error.kind() == io::ErrorKind::NotFound => {
            make_folders(parent)?;
            fs::create_dir(folder)
        }
        (made, _) => made,
    };
    match made {
        Ok(()) => Ok(()),
        // Python's second `mkdir` of the folder makes none above it, so a
        // folder above it that is gone again fails it, whatever is there.
        Err(error)
            if (error.kind() != io::ErrorKind::NotFound)
                && fs::metadata(folder).is_ok_and(|metadata| metadata.is_dir()) =>
        {
            Ok(())
        }
        Err(error) => Err(MakeFoldersError {
            path: folder.to_path_buf(),
            error,
        }),
    }
}

/// Makes the folder `folder`, as Python's `Path.mkdir` with `exist_ok` set
/// and `parents` not set makes it: a folder that is there, or that another
/// process makes meanwhile, is no failure, and a folder above it that is
/// missing is.
///
/// # Errors
///
/// Returns [`MakeFoldersError`] where the folder cannot be made and is no
/// folder after the attempt, such as one whose name a file holds or whose
/// parent is gone.
pub(crate) fn make_folder(folder: &Path) -> Result<(), MakeFoldersError> {
    match fs::create_dir(folder) {
        Ok(()) => Ok(()),
        // Python passes over any failure but a missing parent where a folder
        // stands at the name after the attempt, since a file system may
        // report another error first for a folder that is there.
        Err(error)
            if (error.kind() != io::ErrorKind::NotFound)
                && fs::metadata(folder).is_ok_and(|metadata| metadata.is_dir()) =>
        {
            Ok(())
        }
        Err(error) => Err(MakeFoldersError {
            path: folder.to_path_buf(),
            error,
        }),
    }
}

/// Returns the name the temporary file of a write to the file `path` opens
/// with: a dot, the file's name and a dot, as v1 names one.
fn prefix_of(path: &Path) -> OsString {
    let mut prefix = OsString::from(".");
    prefix.push(path.file_name().unwrap_or_default());
    prefix.push(".");
    prefix
}

/// Makes the temporary file of a write to the file `path` in its folder
/// `folder`, its name opening with `prefix`, and returns it with the mode a
/// new file is made with where it was made under that mode.
///
/// It is made under mode 0600 unless a look at the file finds nothing
/// there. A look that fails for another reason makes it under 0600, and
/// the look after the write reports that failure, as v1 reports it.
fn stage(
    path: &Path,
    folder: &Path,
    prefix: &OsStr,
) -> Result<(NamedTempFile, Option<u32>), WriteAtomicError> {
    match fs::metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let staged = make(folder, prefix, NEW_FILE_MODE)?;
            let created = mode_of(&staged)?;
            Ok((staged, Some(created)))
        }
        _ => Ok((make(folder, prefix, STAGED_MODE)?, None)),
    }
}

/// Returns the mode the file `path` keeps, as a look at it after the write
/// finds it, or a new file's mode where it is not there: `created`, the mode
/// [`stage`] made its temporary file under, or else the mode of a file made
/// in `folder` to be asked, its name opening with `prefix`.
///
/// A file that went after the first look had its temporary file made under
/// 0600, so its mode is no new file's.
fn kept_mode(
    path: &Path,
    folder: &Path,
    prefix: &OsStr,
    created: Option<u32>,
) -> Result<u32, WriteAtomicError> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(metadata.permissions().mode()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => match created {
            Some(created) => Ok(created),
            None => mode_of(&make(folder, prefix, NEW_FILE_MODE)?),
        },
        Err(error) => Err(naming(path)(error)),
    }
}

/// Makes a file in `folder` whose name is `prefix` and random characters,
/// as v1 names one, under `mode` less the umask, which is removed when it is
/// dropped.
///
/// A name the file system finds too long is drawn once more from the prefix
/// [`shortened`] cuts, so a file whose own name fits its folder can be
/// written however near the limit that name is.
fn make(folder: &Path, prefix: &OsStr, mode: u32) -> Result<NamedTempFile, WriteAtomicError> {
    make_at(folder, prefix, mode, None)
}

/// Uses the held directory for managed writes, including a retry with a shorter name.
fn make_at(
    folder: &Path,
    prefix: &OsStr,
    mode: u32,
    parent: Option<&OwnedFd>,
) -> Result<NamedTempFile, WriteAtomicError> {
    let made = make_named(folder, prefix, mode, parent);
    if let Err(WriteAtomicError::Os { error, .. }) = &made
        && error.kind() == io::ErrorKind::InvalidFilename
        && let Some(shorter) = shortened(prefix)
    {
        return make_named(folder, &shorter, mode, parent);
    }
    made
}

/// Returns `prefix`, a dot, a file's name and a dot, with the last
/// characters of the name cut, as many as the dots and the random
/// characters add to it, or `None` where the name holds fewer.
///
/// A temporary name drawn from it is then no longer than the file's own,
/// counted in bytes or in characters, as a file system counts a name's
/// length. A byte that is no UTF-8 counts as a character.
fn shortened(prefix: &OsStr) -> Option<OsString> {
    let bytes = prefix.as_bytes();
    let name = bytes.get(1..bytes.len().checked_sub(1)?)?;
    let mut cut = name.len();
    for _ in 0..RANDOM_CHARACTERS + 2 {
        cut = cut.checked_sub(1)?;
        // A continuation byte belongs to the character before it.
        while cut > 0 && (name[cut] & 0xc0) == 0x80 {
            cut -= 1;
        }
    }
    let mut shorter = b".".to_vec();
    shorter.extend_from_slice(&name[..cut]);
    shorter.push(b'.');
    Some(OsString::from_vec(shorter))
}

/// Makes the file [`make`] makes, its name drawn from `prefix` alone.
///
/// The file is opened here, so a failure keeps the number of its error and
/// the name it asked for.
fn make_named(
    folder: &Path,
    prefix: &OsStr,
    mode: u32,
    parent: Option<&OwnedFd>,
) -> Result<NamedTempFile, WriteAtomicError> {
    let mut asked = None;
    let made = Builder::new()
        .prefix(prefix)
        .rand_bytes(RANDOM_CHARACTERS)
        // The managed writer removes its temporary name through the same directory handle.
        .disable_cleanup(parent.is_some())
        .make_in(folder, |name| {
            asked = Some(name.to_path_buf());
            if let Some(parent) = parent {
                let leaf = name.file_name().expect("a temporary file has a name");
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
        });
    made.map_err(naming(asked.as_deref().unwrap_or(folder)))
}

/// Returns the mode the file `made` was made with.
fn mode_of(made: &NamedTempFile) -> Result<u32, WriteAtomicError> {
    Ok(made
        .as_file()
        .metadata()
        .map_err(naming(made.path()))?
        .permissions()
        .mode())
}

/// Closes `file` and returns the failure the system reports at the close,
/// which std's drop of a file passes over.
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

/// Returns the function that makes a step's error the failure of a step
/// whose call names `path`.
fn naming(path: &Path) -> impl FnOnce(io::Error) -> WriteAtomicError {
    |error| WriteAtomicError::Os {
        path: path.to_path_buf(),
        error,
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

    /// Checks both fallbacks on an open directory after another process moves it.
    #[test_case(true; "hard link")]
    #[test_case(false; "last check and rename")]
    fn creation_fallbacks_respect_claims_in_the_open_folder(link: bool) -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let folder = top.path().join("notes");
        let moved = top.path().join("moved");
        fs::create_dir(&folder)?;
        let parent = File::open(&folder)?.into();
        File::create(folder.join(".stage"))?.write_all(b"planned")?;
        fs::rename(&folder, &moved)?;
        fs::create_dir(&folder)?;
        let index = moved.join("_index.md");
        let name = OsStr::new("_index.md");
        {
            let mut pending = Pending {
                parent: &parent,
                name: OsStr::new(".stage"),
                remove: true,
            };
            let mut create = || {
                if link {
                    pending.link(name)
                } else {
                    pending.rename_if_free(name)
                }
            };
            symlink("missing", &index)?;
            assert!(!create()?);
            assert_eq!(fs::read_link(&index)?, Path::new("missing"));
            fs::remove_file(&index)?;
            File::create(&index)?.write_all(b"claimed")?;
            assert!(!create()?);
            assert_eq!(fs::read(&index)?, b"claimed");
            fs::remove_file(&index)?;
            assert!(create()?);
        }
        assert_eq!(fs::read(index)?, b"planned");
        assert_eq!(fs::read_dir(moved)?.count(), 1);
        assert_eq!(fs::read_dir(folder)?.count(), 0);
        Ok(())
    }

    /// Checks that no publication method mistakes lost access to the open folder for a claim.
    #[test]
    fn a_denied_lookup_stops_publication() -> anyhow::Result<()> {
        if rustix::process::geteuid().is_root() {
            return Ok(());
        }
        let top = TempDir::new()?;
        let folder = top.path();
        let parent = File::open(folder)?.into();
        let name = OsStr::new("_index.md");
        File::create(folder.join(".stage"))?.write_all(b"planned")?;
        File::create(folder.join(name))?.write_all(b"claimed")?;
        let mut pending = Pending {
            parent: &parent,
            name: OsStr::new(".stage"),
            remove: true,
        };
        let permissions = fs::metadata(folder)?.permissions();
        fs::set_permissions(folder, Permissions::from_mode(0o000))?;
        let create = pending.publish(name, true);
        let link = pending.link(name);
        let fallback = pending.rename_if_free(name);
        fs::set_permissions(folder, permissions)?;
        drop(pending);

        assert_eq!(create, Err(Errno::ACCESS));
        assert_eq!(link, Err(Errno::ACCESS));
        assert_eq!(fallback, Err(Errno::ACCESS));
        assert_eq!(fs::read(folder.join(name))?, b"claimed");
        assert_eq!(fs::read_dir(folder)?.count(), 1);
        Ok(())
    }

    /// Checks that shortening the stage never changes which names the folder accepts.
    #[test_case(255 - "語.md".len(); "255 bytes")]
    #[test_case(255 - "語.md".chars().count(); "255 characters")]
    fn managed_writes_respect_the_volumes_name_limit(prefix: usize) -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let folder = top.path();
        let parent = File::open(folder)?.into();
        // A shortened stage fits either limit. The destination must keep its full name.
        let target = folder.join(format!("{}語.md", "a".repeat(prefix)));
        let direct = File::create(&target);
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);
        let create = write_managed(&parent, &target, b"new", true, context);
        let replace = write_managed(&parent, &target, b"edited", false, context);

        match direct {
            Ok(_) => {
                assert!(!create?);
                assert!(replace?);
                assert_eq!(fs::read(target)?, b"edited");
                assert_eq!(fs::read_dir(folder)?.count(), 1);
            }
            Err(error) => {
                assert_eq!(error.kind(), io::ErrorKind::InvalidFilename);
                assert!(matches!(
                    create,
                    Err(WriteAtomicError::Replace { to, error, .. })
                        if to == target && error.kind() == io::ErrorKind::InvalidFilename
                ));
                assert!(matches!(
                    replace,
                    Err(WriteAtomicError::Os { path, error })
                        if path == target && error.kind() == io::ErrorKind::InvalidFilename
                ));
                assert_eq!(fs::read_dir(folder)?.count(), 0);
            }
        }
        Ok(())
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
            other => anyhow::bail!("unexpected failure: {other}"),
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
        assert_eq!(fs::metadata(&staged.staged)?.mode() & 0o077, 0);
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

    /// Checks that two writers offered the same temporary name each keep their own bytes.
    #[test]
    fn a_temporary_name_collision_never_overwrites_another_writer() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let target = top.path().join("page.md");
        // Replay the first draw without assuming how tempfile generates the name.
        fastrand::seed(7);
        let first = write_staged(&target, b"private")?;
        fastrand::seed(7);
        let stopped = AtomicBool::new(false);
        write_atomic(&target, b"published", Context::new(&stopped))?;
        assert_eq!(fs::read(&target)?, b"published");
        assert_eq!(fs::read(&first.staged)?, b"private");
        drop(first);
        assert_eq!(fs::read_dir(top.path())?.count(), 1);
        Ok(())
    }

    /// Checks that a shorter temporary name never splits a character on a character-limited volume.
    #[test_case("語語語語語語語語語.md", Some(".語語."); "multibyte characters")]
    #[test_case("abcdefg.md", Some(".."); "just enough room")]
    #[test_case("abcdef.md", None; "too short to cut")]
    fn shortening_a_prefix_counts_characters(name: &str, expected: Option<&str>) {
        let prefix = format!(".{name}.");
        assert_eq!(shortened(OsStr::new(&prefix)), expected.map(OsString::from));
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
