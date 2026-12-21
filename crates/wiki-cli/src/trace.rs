//! The identity record, which tells a harness which binary it ran.

use std::fs::OpenOptions;
use std::io;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use wiki_core::search;

/// The name of this engine in the record.
const ENGINE: &str = "rust";

/// The commit of the checkout the binary was built in, which the build script
/// reads. A build outside a checkout has none.
const BUILD: &str = env!("WIKI_BUILD_ID");

/// Appends the identity record to the file at `path`: one line of JSON that
/// holds the engine's name, its version and its build id.
///
/// The record vouches for the whole binary, so it is written only once the
/// bundled SQLite has matched a row of a full-text table. A harness refuses a
/// run that left no record, which is all a failure here needs: nothing is
/// reported.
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
    // A failed write leaves no record, and the missing record is the report.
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
