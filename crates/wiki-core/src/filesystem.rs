//! The one way the engine writes a file of a wiki: whole or not at all, as
//! v1's `wiki.util.filesystem.write_atomic` writes one.

use std::ffi::OsString;
use std::fs;
use std::fs::Permissions;
use std::io;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use tempfile::Builder;
use wiki_pytext::path;

use crate::context::Context;
use crate::context::Interrupted;
use crate::path_error::os_error_text;

/// The mode a new file is made with, less the process's umask, as Python
/// makes one.
const NEW_FILE_MODE: u32 = 0o666;

/// The random characters of a temporary file's name, as many as Python's
/// `mkstemp` gives it.
const RANDOM_CHARACTERS: usize = 8;

/// The failure of [`write_atomic`].
#[derive(Debug, thiserror::Error)]
pub enum WriteAtomicError {
    /// The temporary file cannot be made or written, or cannot take the
    /// place of the file, as Python's `OSError` words it, with the file.
    #[error("{}: {}", os_error_text(.error), path::py_repr(.path))]
    Os {
        /// The file.
        path: PathBuf,
        /// The error of the step that failed.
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
/// walk of the wiki passes it by. The new file keeps the mode of the file
/// it replaces, or takes the mode a new file is made with. Whatever step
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
/// Returns [`WriteAtomicError::Os`] where a step fails, and
/// [`WriteAtomicError::Interrupted`] where the run is asked to stop.
pub fn write_atomic(
    path: &Path,
    bytes: &[u8],
    context: Context<'_>,
) -> Result<(), WriteAtomicError> {
    let failed = |error: io::Error| WriteAtomicError::Os {
        path: path.to_path_buf(),
        error,
    };
    let folder = path.parent().unwrap_or(Path::new(""));
    let mut prefix = OsString::from(".");
    prefix.push(path.file_name().unwrap_or_default());
    prefix.push(".");
    // The guard removes the temporary file when it is dropped, on every
    // path that leaves before the rename.
    let mut staged = Builder::new()
        .prefix(&prefix)
        .rand_bytes(RANDOM_CHARACTERS)
        .permissions(Permissions::from_mode(NEW_FILE_MODE))
        .tempfile_in(folder)
        .map_err(failed)?;
    staged.write_all(bytes).map_err(failed)?;
    // The file's own mode is kept; a new file keeps the mode it was made
    // with, which the umask has already cut.
    match fs::metadata(path) {
        Ok(metadata) => {
            let mode = metadata.permissions().mode() & 0o777;
            fs::set_permissions(staged.path(), Permissions::from_mode(mode)).map_err(failed)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(failed(error)),
    }
    context.check_interrupt()?;
    staged.persist(path).map_err(|error| failed(error.error))?;
    Ok(())
}
