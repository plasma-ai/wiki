//! File signatures shared by the search and word-count caches.

use std::fs::Metadata;
use std::os::unix::fs::MetadataExt as _;

use serde::Deserialize;
use serde::Serialize;

/// The change time catches in-place edits that restore the modification
/// time, provided the file system's clock has advanced.
/// The device and inode distinguish replacements within one clock tick.
/// Both times keep seconds and nanoseconds separate for the full Unix range.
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
}
