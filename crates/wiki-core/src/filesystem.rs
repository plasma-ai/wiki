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
use std::os::fd::IntoRawFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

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
    let made = make_named(folder, prefix, mode);
    if let Err(WriteAtomicError::Os { error, .. }) = &made
        && error.kind() == io::ErrorKind::InvalidFilename
        && let Some(shorter) = shortened(prefix)
    {
        return make_named(folder, &shorter, mode);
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
fn make_named(folder: &Path, prefix: &OsStr, mode: u32) -> Result<NamedTempFile, WriteAtomicError> {
    let mut asked = None;
    let made = Builder::new()
        .prefix(prefix)
        .rand_bytes(RANDOM_CHARACTERS)
        .make_in(folder, |name| {
            asked = Some(name.to_path_buf());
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

    /// A failed exclusive create on a file system without hard links may
    /// still publish a new file, but must leave existing names alone.
    #[test_case(libc::ENOTSUP ; "unsupported")]
    #[test_case(libc::EPERM ; "operation not permitted")]
    fn a_fallback_create_checks_the_name_again(code: i32) -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let target = top.path().join("file.md");
        let create = |text: &[u8]| -> anyhow::Result<bool> {
            let mut staged = NamedTempFile::new_in(top.path())?;
            staged.write_all(text)?;
            let failed = PathPersistError {
                path: staged.into_temp_path(),
                error: io::Error::from_raw_os_error(code),
            };
            Ok(failed_create(&target, failed)?)
        };
        assert!(create(b"first")?);
        assert!(!create(b"second")?);
        assert_eq!(fs::read(&target)?, b"first");
        fs::remove_file(&target)?;
        let missing = top.path().join("missing");
        symlink(&missing, &target)?;
        assert!(!create(b"third")?);
        assert_eq!(fs::read_link(&target)?, missing);
        assert_eq!(fs::read_dir(top.path())?.count(), 1);
        Ok(())
    }

    /// A lost parent can fail the fallback check or the rename itself.
    /// Unrelated I/O failures must never retry with an ordinary rename.
    #[test_case(libc::ENOTSUP, "file/page.md", true ; "the parent is now a file")]
    #[test_case(libc::ENOTSUP, "gone/page.md", false ; "the folder is gone")]
    #[test_case(libc::EIO, "page.md", false ; "a write error")]
    fn a_failed_create_reports_the_path_and_removes_the_stage(
        code: i32,
        name: &str,
        check_failed: bool,
    ) -> anyhow::Result<()> {
        let top = TempDir::new()?;
        File::create(top.path().join("file"))?;
        let target = top.path().join(name);
        let failed = PathPersistError {
            path: NamedTempFile::new_in(top.path())?.into_temp_path(),
            error: io::Error::from_raw_os_error(code),
        };
        let error = failed_create(&target, failed).expect_err("creating the file should fail");
        if check_failed {
            assert!(matches!(error, WriteAtomicError::Os { path, .. } if path == target));
        } else {
            assert!(matches!(error, WriteAtomicError::Replace { to, .. } if to == target));
        }
        assert_eq!(fs::read_dir(top.path())?.count(), 1);
        Ok(())
    }

    /// Checks that the temporary file of a file that is there is made under
    /// mode 0600, before a byte of the new text is written, as v1 makes it,
    /// and that of a new file under a new file's mode, which it returns.
    #[test]
    fn a_staged_file_shows_no_other_user_more_than_the_file_does() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let target = top.path().join("page.md");
        let prefix = OsStr::new(".page.md.");
        let made = File::create(top.path().join("new"))?.metadata()?;
        let new = made.permissions().mode();
        // The file is not there.
        let (staged, created) = stage(&target, top.path(), prefix)?;
        assert_eq!(mode_of(&staged)?, new);
        assert_eq!(created, Some(new));
        // The file is there, and any user may read it.
        File::create(&target)?.set_permissions(Permissions::from_mode(0o644))?;
        let (staged, created) = stage(&target, top.path(), prefix)?;
        assert_eq!(mode_of(&staged)? & 0o777, 0o600);
        assert_eq!(created, None);
        Ok(())
    }

    /// Checks that a file that is there keeps its mode, and that one that
    /// went after the first look takes a new file's mode rather than the
    /// 0600 its temporary file was made under, from a file made to be asked
    /// and then removed.
    #[test]
    fn a_file_gone_after_the_first_look_takes_a_new_files_mode() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let target = top.path().join("page.md");
        let prefix = OsStr::new(".page.md.");
        let made = File::create(top.path().join("new"))?.metadata()?;
        let new = made.permissions().mode();
        File::create(&target)?.set_permissions(Permissions::from_mode(0o640))?;
        let (_staged, created) = stage(&target, top.path(), prefix)?;
        let kept = kept_mode(&target, top.path(), prefix, created)?;
        assert_eq!(kept & 0o777, 0o640);
        // The file goes after the first look.
        fs::remove_file(&target)?;
        assert_eq!(kept_mode(&target, top.path(), prefix, created)?, new);
        // The folder holds the file made at the start and the temporary
        // file, and no file made to be asked.
        let names = fs::read_dir(top.path())?.collect::<Result<Vec<_>, _>>()?;
        assert_eq!(names.len(), 2, "{names:?}");
        Ok(())
    }

    /// Checks that a temporary name another file holds is drawn again, as
    /// v1 draws it: the write lands, and each file that held a name it drew
    /// is left as it was, never taken for its own temporary file.
    ///
    /// The thread's generator is seeded, and `tempfile` draws a write's
    /// names from a fork of it, so the names are known before the write.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files that hold the names, which nothing reads yet"
    )]
    fn a_taken_temporary_name_is_drawn_again() -> anyhow::Result<()> {
        const SEED: u64 = 7;
        static RUNNING: AtomicBool = AtomicBool::new(false);
        let top = TempDir::new()?;
        let target = top.path().join("page.md");
        let prefix = prefix_of(&target);
        fastrand::seed(SEED);
        let mut forked = fastrand::Rng::new();
        let mut drawn = Vec::new();
        for _ in 0..3 {
            let mut name = prefix.clone();
            name.push(
                std::iter::repeat_with(|| forked.alphanumeric())
                    .take(RANDOM_CHARACTERS)
                    .collect::<String>(),
            );
            drawn.push(top.path().join(name));
        }
        // The first two names are taken, so a make draws the third.
        for taken in &drawn[..2] {
            fs::write(taken, "another file\n")?;
        }
        fastrand::seed(SEED);
        assert_eq!(make(top.path(), &prefix, STAGED_MODE)?.path(), drawn[2]);
        // The write draws the same names, and lands.
        fastrand::seed(SEED);
        write_atomic(&target, b"text\n", Context::new(&RUNNING))?;
        assert_eq!(fs::read(&target)?, b"text\n");
        for taken in &drawn[..2] {
            assert_eq!(fs::read(taken)?, b"another file\n");
        }
        let mut names = Vec::new();
        for entry in fs::read_dir(top.path())? {
            names.push(entry?.path());
        }
        names.sort();
        let mut expected = vec![target, drawn[0].clone(), drawn[1].clone()];
        expected.sort();
        assert_eq!(names, expected);
        Ok(())
    }

    /// Checks that the prefix of a temporary name loses whole characters of
    /// the file's name, as many as the dots and the random characters add,
    /// and that a name with fewer gives no prefix.
    #[test_case("abcdefghijkl.md", Some("abcde") ; "one byte a character")]
    #[test_case("語語語語語語語語語.md", Some("語語") ; "three bytes a character")]
    #[test_case("abcdefg.md", Some("") ; "a name of as many characters")]
    #[test_case("abcdef.md", None ; "a name of fewer characters")]
    fn a_prefix_is_cut_by_whole_characters(name: &str, kept: Option<&str>) {
        let prefix = format!(".{name}.");
        let cut = kept.map(|kept| OsString::from(format!(".{kept}.")));
        assert_eq!(shortened(OsStr::new(&prefix)), cut);
    }

    /// Checks that the folders above a folder are made where they are
    /// missing, that a folder that is there is no failure, and that a
    /// failure names the folder whose making failed, as Python names it:
    /// one above the folder asked for where that one is missing and cannot
    /// be made, and the folder itself where a file holds its name.
    #[test]
    fn folders_are_made_as_python_makes_them() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let deep = top.path().join("a/b/c");
        make_folders(&deep)?;
        assert!(deep.is_dir());
        make_folders(&deep)?;
        let locked = top.path().join("locked");
        fs::create_dir(&locked)?;
        fs::set_permissions(&locked, Permissions::from_mode(0o555))?;
        let made = make_folders(&locked.join("x/y"));
        fs::set_permissions(&locked, Permissions::from_mode(0o755))?;
        let failed = made.expect_err("a folder in a locked folder should fail");
        assert_eq!(failed.path, locked.join("x"));
        assert_eq!(failed.error.raw_os_error(), Some(libc::EACCES));
        File::create(top.path().join("file"))?;
        let failed =
            make_folders(&top.path().join("file")).expect_err("a folder a file holds should fail");
        assert_eq!(failed.path, top.path().join("file"));
        assert_eq!(failed.error.raw_os_error(), Some(libc::EEXIST));
        Ok(())
    }
}
