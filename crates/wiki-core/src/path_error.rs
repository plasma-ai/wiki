//! Filesystem errors with the affected path.

use std::io;
use std::path::Path;
use std::path::PathBuf;

/// A filesystem error and the path passed to the operation.
#[derive(Debug, thiserror::Error)]
#[error("cannot access {path:?}")]
pub struct PathError {
    /// The path passed to the filesystem.
    pub path: PathBuf,
    /// The underlying I/O error.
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
