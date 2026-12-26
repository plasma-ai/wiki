//! Directory, ignore rules and file signatures shared by all three caches.

use std::fs;
use std::fs::Metadata;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use serde::Deserialize;
use serde::Serialize;

use crate::context::Context;
use crate::filesystem;
use crate::filesystem::WriteAtomicError;

/// Cache directory relative to the wiki root.
pub(crate) const CACHE: &str = ".wiki/cache";

/// Leave an existing ignore file alone. Git ignores symlinked ignore
/// files, so neither replace a link nor publish cache data beside one.
pub(crate) fn ensure_gitignore(
    directory: &Path,
    context: Context<'_>,
) -> Result<(), WriteAtomicError> {
    let path = directory.join(".gitignore");
    let metadata = match path.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if filesystem::write_new(&path, b"*\n", context)? {
                return Ok(());
            }
            // Another writer claimed the name first.
            path.symlink_metadata()
        }
        result => result,
    };
    let error = match metadata {
        Ok(file) if file.is_file() => return Ok(()),
        Ok(_) => io::Error::other("the cache needs a regular .gitignore file"),
        Err(error) => error,
    };
    Err(WriteAtomicError::Os { path, error })
}

/// The metadata persisted with a cached file.
///
/// Change time catches edits that restore the modification time once the
/// filesystem clock advances. Device and inode distinguish replacements
/// within one tick. Both times keep seconds and nanoseconds separate for
/// the full Unix range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Signature {
    pub(crate) mtime: (i64, i64),
    pub(crate) ctime: (i64, i64),
    pub(crate) size: u64,
    pub(crate) dev: u64,
    pub(crate) ino: u64,
}

impl Signature {
    /// Returns the signature from the same metadata that identified the file.
    pub(crate) fn from_metadata(metadata: &Metadata) -> Self {
        Self {
            mtime: (metadata.mtime(), metadata.mtime_nsec()),
            ctime: (metadata.ctime(), metadata.ctime_nsec()),
            size: metadata.size(),
            dev: metadata.dev(),
            ino: metadata.ino(),
        }
    }

    /// Both indexes select the path first, then the signature in the
    /// order used by `signature_params!`. SQLite integers are signed,
    /// so preserve the bits of unsigned metadata in both directions.
    pub(crate) fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            mtime: (row.get(1)?, row.get(2)?),
            ctime: (row.get(3)?, row.get(4)?),
            size: row.get::<_, i64>(5)?.cast_unsigned(),
            dev: row.get::<_, i64>(6)?.cast_unsigned(),
            ino: row.get::<_, i64>(7)?.cast_unsigned(),
        })
    }
}

/// Binds the signature followed by the index-specific fields.
/// For example, `signature_params![signature, id]` binds a metadata-only update.
macro_rules! signature_params {
    ($signature:ident, $($field:expr),+ $(,)?) => {
        rusqlite::params![
            $signature.mtime.0,
            $signature.mtime.1,
            $signature.ctime.0,
            $signature.ctime.1,
            $signature.size.cast_signed(),
            $signature.dev.cast_signed(),
            $signature.ino.cast_signed(),
            $($field),+
        ]
    };
}

pub(crate) use signature_params;

/// A page's state on disk or in a search index.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stat {
    /// The signature to compare against the index.
    Present(Signature),
    /// The page has gone since the walk or has no entry in the index.
    Gone,
    /// The page may still be present. Keep its row and try again next time.
    Failed,
}

/// Reads a page's signature without following a link that took its place.
pub(crate) fn stat(path: &Path) -> Stat {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Stat::Present(Signature::from_metadata(&metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Stat::Gone,
        Ok(_) | Err(_) => Stat::Failed,
    }
}
