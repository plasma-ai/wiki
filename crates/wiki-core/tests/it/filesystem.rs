//! Tests for the atomic write of a file, which hold v1's tests of
//! `write_atomic` under their names: the bytes land as given, a rewrite
//! keeps the file's mode, and a write that fails or is asked to stop leaves
//! the file as it was and no temporary file behind.

use std::fs;
use std::fs::File;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::filesystem;
use wiki_core::filesystem::WriteAtomicError;

use crate::support::TestResult;

/// A run that is never asked to stop.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// A run asked to stop before it begins.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// Checks that the bytes land as they are given: text with its line ends,
/// and bytes that are not UTF-8, carriage returns and all, as v1's
/// `test_write_atomic_writes_lf_bytes` and
/// `test_write_atomic_writes_bytes_as_given` hold.
#[test_case("page.md", b"alpha\nbeta\n"; "text")]
#[test_case(".gitattributes", b"# caf\xe9\r\n*.png binary\r\n"; "bytes that are not UTF-8")]
fn write_atomic_writes_the_bytes_as_given(name: &str, bytes: &[u8]) -> TestResult {
    let folder = TempDir::new()?;
    let target = folder.path().join(name);

    filesystem::write_atomic(&target, bytes, Context::new(&RUNNING))?;
    assert_eq!(fs::read(&target)?, bytes);
    assert_eq!(names(folder.path())?, [PathBuf::from(name)]);
    Ok(())
}

/// Checks that a rewrite keeps the file's mode, as v1's
/// `test_write_atomic_preserves_mode` holds, and that a new file takes the
/// mode any new file of the process takes.
#[test]
fn write_atomic_preserves_mode() -> TestResult {
    let folder = TempDir::new()?;
    let target = folder.path().join("page.md");
    let context = Context::new(&RUNNING);

    filesystem::write_atomic(&target, b"first\n", context)?;
    let created = File::create(folder.path().join("created"))?.metadata()?;
    assert_eq!(mode(&target)?, created.permissions().mode() & 0o777);
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600))?;
    filesystem::write_atomic(&target, b"second\n", context)?;
    assert_eq!(fs::read(&target)?, b"second\n");
    assert_eq!(mode(&target)?, 0o600);
    Ok(())
}

/// Checks that a write to a link replaces the link with a plain file, which
/// takes the mode of the file the link led to and leaves that file as it
/// was, as v1's `os.replace` replaces a link.
#[test]
fn a_write_to_a_link_replaces_the_link_with_a_plain_file() -> TestResult {
    let folder = TempDir::new()?;
    let led = folder.path().join("led.md");
    let target = folder.path().join("page.md");
    let context = Context::new(&RUNNING);
    filesystem::write_atomic(&led, b"led\n", context)?;
    fs::set_permissions(&led, fs::Permissions::from_mode(0o640))?;
    unix::fs::symlink("led.md", &target)?;

    filesystem::write_atomic(&target, b"updated\n", context)?;
    assert!(fs::symlink_metadata(&target)?.is_file());
    assert_eq!(fs::read(&target)?, b"updated\n");
    assert_eq!(mode(&target)?, 0o640);
    assert_eq!(fs::read(&led)?, b"led\n");
    Ok(())
}

/// Checks that a write that fails leaves the file as it was and no
/// temporary file, as v1's `test_write_atomic_failure_discards_temp` and
/// `test_write_atomic_unencodable_discards_temp` hold: one whose rename
/// fails, over a folder that holds a file, and one that fails after its
/// temporary file is written, at a link that leads to itself.
#[test_case(Fault::Folder; "the rename fails")]
#[test_case(Fault::Loop; "the file cannot be asked for its mode")]
fn a_write_that_fails_leaves_no_temp_file(fault: Fault) -> TestResult {
    let folder = TempDir::new()?;
    let target = folder.path().join("page.md");
    match fault {
        Fault::Folder => {
            fs::create_dir(&target)?;
            File::create(target.join("kept"))?;
        }
        Fault::Loop => unix::fs::symlink("page.md", &target)?,
    }
    let before = names(folder.path())?;

    let written = filesystem::write_atomic(&target, b"updated\n", Context::new(&RUNNING));
    assert!(
        matches!(written, Err(WriteAtomicError::Os { ref path, .. }) if *path == target),
        "{written:?}"
    );
    assert_eq!(names(folder.path())?, before);
    Ok(())
}

/// Checks that a write the run is asked to stop leaves the file as it was
/// and no temporary file, as an interrupt leaves v1's.
#[test]
fn an_interrupted_write_leaves_no_temp_file() -> TestResult {
    let folder = TempDir::new()?;
    let target = folder.path().join("page.md");
    filesystem::write_atomic(&target, b"original\n", Context::new(&RUNNING))?;

    let written = filesystem::write_atomic(&target, b"updated\n", Context::new(&STOPPED));
    assert!(
        matches!(written, Err(WriteAtomicError::Interrupted(_))),
        "{written:?}"
    );
    assert_eq!(fs::read(&target)?, b"original\n");
    assert_eq!(names(folder.path())?, [PathBuf::from("page.md")]);
    Ok(())
}

/// How a write is made to fail.
#[derive(Debug, Clone, Copy)]
enum Fault {
    /// The file's path holds a folder that holds a file.
    Folder,
    /// The file's path holds a link that leads to itself.
    Loop,
}

/// Returns the names in `folder`, sorted.
fn names(folder: &Path) -> TestResult<Vec<PathBuf>> {
    let mut names = fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| PathBuf::from(entry.file_name())))
        .collect::<Result<Vec<_>, _>>()?;
    names.sort();
    Ok(names)
}

/// Returns the permission bits of the file `path`.
fn mode(path: &Path) -> TestResult<u32> {
    Ok(fs::metadata(path)?.permissions().mode() & 0o777)
}
