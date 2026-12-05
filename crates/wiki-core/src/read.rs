//! The reads of a wiki's files, as v1's `Wiki` reads them (`_read_text`,
//! `_has_crlf` and `_current_text`): text as UTF-8 with every line end
//! written as `\n`, and the bytes of a file only where a carriage return in
//! them is asked about.
//!
//! A file is named by its path relative to the wiki's root, as v1's walk
//! spells it: its names joined with `/`, with no empty name and no `.` or
//! `..`. A message names the file so, and a plan's staged text is found
//! under that spelling.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::codec;
use wiki_pytext::path;

use crate::path_error::os_error_text;

/// The failure of a read of a wiki's file.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// The file holds bytes that are not UTF-8, as v1's `PageDecodeError`
    /// words it.
    #[error("{path}: not valid UTF-8 at byte {start}; re-save the file as UTF-8")]
    Decode {
        /// The file, relative to the wiki's root.
        path: String,
        /// Where in the file the first byte that does not decode is.
        start: usize,
    },
    /// The file cannot be read, as Python's `OSError` of the read words it,
    /// with the file.
    #[error("{}: {}", os_error_text(.error), path::py_repr(.path))]
    Os {
        /// The file.
        path: PathBuf,
        /// The error of the read.
        error: io::Error,
    },
}

/// Reads the file `relative` below the wiki's root `root` as v1's
/// `_read_text` does: as UTF-8, with each `\r\n` and each other `\r` written
/// as `\n`.
///
/// # Errors
///
/// Returns [`ReadError::Decode`], which names the file, for bytes that are
/// not UTF-8, and [`ReadError::Os`] where the file cannot be read, a file
/// that is gone among them.
pub fn read_text(root: &Path, relative: &str) -> Result<String, ReadError> {
    let path = root.join(relative);
    let bytes = fs::read(&path).map_err(|error| ReadError::Os { path, error })?;
    codec::read_text(&bytes)
        .map(|text| text.into_owned())
        .map_err(|error| ReadError::Decode {
            path: relative.to_owned(),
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
/// Returns [`ReadError::Os`] where the file is there and cannot be read.
pub fn has_crlf(root: &Path, relative: &str) -> Result<bool, ReadError> {
    let path = root.join(relative);
    match fs::read(&path) {
        Ok(bytes) => Ok(bytes.contains(&b'\r')),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(ReadError::Os { path, error }),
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
    relative: &str,
    overlay: Option<&HashMap<String, String>>,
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
