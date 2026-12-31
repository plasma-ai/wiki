//! The identity record, which tells a harness which binary it ran.

use std::fs;
use std::fs::OpenOptions;
use std::io;
use std::io::Write as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use wiki_core::search;

/// The name of this engine in the record.
const ENGINE: &str = "rust";

/// The commit of the checkout the binary was built in, which the build script
/// reads. A build outside a checkout has none.
const BUILD: &str = env!("WIKI_BUILD_ID");

/// Record the binary's identity only after the bundled SQLite passes a
/// full-text query. A missing record signals a failed check or write.
pub(crate) fn append(path: &Path) {
    if search::check_full_text().is_err() {
        return;
    }
    // None of the three values holds a character that JSON escapes: a Cargo
    // version, and a commit id or nothing.
    let record = format!(
        "{{\"engine\": \"{ENGINE}\", \"version\": \"{}\", \"build\": \"{BUILD}\"}}\n",
        env!("CARGO_PKG_VERSION"),
    );
    let _ = write(path, &record);
}

/// Appends the assembled records to a regular file without waiting for a reader.
pub(crate) fn write(path: &Path, records: &str) -> io::Result<()> {
    // Open without waiting for a FIFO reader, then check the file we opened.
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Ok(());
    }
    file.write_all(records.as_bytes())
}

/// Rejects extensions belonging to wiki pages or SQLite databases so a
/// misconfigured trace path cannot corrupt user content or index files.
fn has_disallowed_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "db" | "sqlite" | "sqlite3" | "wal" | "shm"
            )
        })
}

/// Appends structured sidecar records with symlink rejection (`O_NOFOLLOW`),
/// private `0600` creation and existing-file permission validation, hard-link
/// and stdout/stderr alias rejection, disallowed-extension refusal, and advisory locking.
pub(crate) fn write_private(path: &Path, records: &str) -> io::Result<()> {
    if has_disallowed_extension(path) {
        return Ok(());
    }
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || (meta.mode() & 0o077) != 0 {
        return Ok(());
    }
    let target_id = (meta.dev(), meta.ino());
    for std_stream in ["/dev/stdout", "/dev/stderr"] {
        if let Ok(stream_meta) = fs::metadata(std_stream)
            && (stream_meta.dev(), stream_meta.ino()) == target_id
        {
            return Ok(());
        }
    }
    file.lock()?;
    let result = file.write_all(records.as_bytes());
    let _ = file.unlock();
    result
}
