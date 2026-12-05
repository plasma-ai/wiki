//! The path context that every filesystem error carries.

use std::io;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::codec;

/// A failed filesystem call, with the path it was given.
#[derive(Debug, thiserror::Error)]
#[error("cannot access {path:?}")]
pub struct PathError {
    /// The path the call was given.
    pub path: PathBuf,
    /// The error the call returned.
    pub source: io::Error,
}

/// Adds path context to the result of a filesystem call.
pub(crate) trait IoResultExt<T> {
    /// Wraps a failure in a [`PathError`] that names `path`.
    fn with_path(self, path: &Path) -> Result<T, PathError>;
}

impl<T> IoResultExt<T> for io::Result<T> {
    fn with_path(self, path: &Path) -> Result<T, PathError> {
        self.map_err(|source| PathError {
            path: path.to_path_buf(),
            source,
        })
    }
}

/// Returns the text Python gives the `OSError` of `error`, without a file:
/// `[Errno 13] Permission denied`, or the error's own text where it has no
/// number.
pub(crate) fn os_error_text(error: &io::Error) -> String {
    error.raw_os_error().map_or_else(
        || error.to_string(),
        |errno| format!("[Errno {errno}] {}", codec::strerror(errno)),
    )
}
