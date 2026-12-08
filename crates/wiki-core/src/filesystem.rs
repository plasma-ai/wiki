//! The one way the engine writes a file of a wiki: whole or not at all, as
//! v1's `wiki.util.filesystem.write_atomic` writes one.

use std::ffi::OsString;
use std::fs;
use std::fs::OpenOptions;
use std::fs::Permissions;
use std::io;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use tempfile::Builder;
use wiki_pytext::codec;
use wiki_pytext::path;

use crate::context::Context;
use crate::context::Interrupted;

/// The mode a new file is made with, less the process's umask, as Python
/// makes one.
const NEW_FILE_MODE: u32 = 0o666;

/// The mode the temporary file holds while it is written, less the
/// process's umask, as Python's `mkstemp` makes one: no other user reads
/// the bytes of a file before it takes the mode it keeps.
const STAGED_MODE: u32 = 0o600;

/// The random characters of a temporary file's name, as many as Python's
/// `mkstemp` gives it.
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
    /// The bytes cannot be written to the temporary file.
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

/// Writes `bytes` to the file `path` as v1's `write_atomic` does: to a
/// temporary file in the same folder, which then takes the file's place, so
/// a reader sees the old file or the new one and never a part of either.
///
/// The temporary file's name opens with a dot and the file's name, so a
/// walk of the wiki passes it by. It is written under mode 0600, less the
/// umask, as Python's `mkstemp` makes one, and then takes the mode of the
/// file it replaces, or the mode a new file is made with. Whatever step
/// fails, and where `context` asks the run to stop before the file is
/// replaced, the temporary file is removed and the file is left as it was.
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
    let folder = path.parent().unwrap_or(Path::new(""));
    let mut prefix = OsString::from(".");
    prefix.push(path.file_name().unwrap_or_default());
    prefix.push(".");
    // The guard removes the temporary file when it is dropped, on every
    // path that leaves before the rename. The file is opened here, so a
    // failure keeps the number of its error and the name it asked for.
    let mut asked = None;
    let made = Builder::new()
        .prefix(&prefix)
        .rand_bytes(RANDOM_CHARACTERS)
        .make_in(folder, |name| {
            asked = Some(name.to_path_buf());
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(NEW_FILE_MODE)
                .open(name)
        });
    let mut staged = made.map_err(naming(asked.as_deref().unwrap_or(folder)))?;
    // The mode the file was made with is the mode of a new file, which the
    // umask has already cut. It is narrowed before a byte is written.
    let created = staged
        .as_file()
        .metadata()
        .map_err(naming(staged.path()))?
        .permissions()
        .mode();
    staged
        .as_file()
        .set_permissions(Permissions::from_mode(created & STAGED_MODE))
        .map_err(naming(staged.path()))?;
    staged
        .write_all(bytes)
        .map_err(|error| WriteAtomicError::Write { error })?;
    // The file's own mode is kept, and a new file takes a new file's.
    let mode = match fs::metadata(path) {
        Ok(metadata) => metadata.permissions().mode(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => created,
        Err(error) => return Err(naming(path)(error)),
    };
    staged
        .as_file()
        .set_permissions(Permissions::from_mode(mode & 0o777))
        .map_err(naming(staged.path()))?;
    context.check_interrupt()?;
    staged
        .persist(path)
        .map_err(|failed| WriteAtomicError::Replace {
            from: failed.file.path().to_path_buf(),
            to: path.to_path_buf(),
            error: failed.error,
        })?;
    Ok(())
}

/// Returns the function that makes a step's error the failure of a step
/// whose call names `path`.
fn naming(path: &Path) -> impl FnOnce(io::Error) -> WriteAtomicError {
    |error| WriteAtomicError::Os {
        path: path.to_path_buf(),
        error,
    }
}
