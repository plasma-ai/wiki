//! Tests for the atomic write of a file, which hold v1's tests of
//! `write_atomic` under their names: the bytes land as given, a rewrite
//! keeps the file's mode, a file whose name is as long as a name may be is
//! written, and a write that fails or is asked to stop leaves the file as it
//! was and no temporary file behind.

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

use crate::support;
use crate::support::TestResult;

/// A run asked to stop before it begins.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// The longest name a folder takes on the file systems the tests run on:
/// 255 bytes on Linux's, and 255 characters on macOS's.
const NAME_MAX: usize = 255;

/// Checks that the bytes land as they are given: text with its line ends,
/// and bytes that are not UTF-8, carriage returns and all, as v1's
/// `test_write_atomic_writes_lf_bytes` and
/// `test_write_atomic_writes_bytes_as_given` hold.
#[test_case("page.md", b"alpha\nbeta\n"; "text")]
#[test_case(".gitattributes", b"# caf\xe9\r\n*.png binary\r\n"; "bytes that are not UTF-8")]
fn write_atomic_writes_the_bytes_as_given(name: &str, bytes: &[u8]) -> TestResult {
    let folder = TempDir::new()?;
    let target = folder.path().join(name);

    filesystem::write_atomic(&target, bytes, support::running())?;
    assert_eq!(fs::read(&target)?, bytes);
    assert_eq!(names(folder.path())?, [PathBuf::from(name)]);
    Ok(())
}

/// New files keep the caller's umask. An occupied name belongs to its
/// current owner, even when it is a link with no target.
#[test]
fn write_new_preserves_occupied_names() -> TestResult {
    let folder = TempDir::new()?;
    let page = folder.path().join("page.md");
    let reference = File::create(folder.path().join("new"))?;
    let context = support::running();
    assert!(filesystem::write_new(&page, b"first", context)?);
    assert_eq!(
        mode(&page)?,
        reference.metadata()?.permissions().mode() & 0o777
    );
    assert!(!filesystem::write_new(&page, b"second", context)?);
    assert_eq!(fs::read(&page)?, b"first");

    fs::remove_file(&page)?;
    unix::fs::symlink("missing", &page)?;
    assert!(!filesystem::write_new(&page, b"third", context)?);
    assert_eq!(fs::read_link(&page)?, Path::new("missing"));
    assert_eq!(
        names(folder.path())?,
        [PathBuf::from("new"), PathBuf::from("page.md")]
    );
    Ok(())
}

/// Checks that a file whose name is [`NAME_MAX`] bytes, the limit where a
/// file system counts bytes, is written new and over itself, and by the
/// writer of a new file, though its temporary name would be longer: the
/// name is cut for the temporary file alone, and no temporary file is left.
///
/// Where a file system counts characters, the three-byte name is under the
/// limit, and the unit test of the cut covers it.
#[test_case("x"; "one byte a character")]
#[test_case("\u{8a9e}"; "three bytes a character")]
fn a_name_as_long_as_the_limit_is_written(character: &str) -> TestResult {
    let folder = TempDir::new()?;
    let name = format!("{}.md", character.repeat((NAME_MAX - 3) / character.len()));
    assert_eq!(name.len(), NAME_MAX);
    let target = folder.path().join(&name);
    let context = support::running();

    filesystem::write_atomic(&target, b"first\n", context)?;
    filesystem::write_atomic(&target, b"second\n", context)?;
    assert_eq!(fs::read(&target)?, b"second\n");
    fs::remove_file(&target)?;
    assert!(filesystem::write_new(&target, b"third\n", context)?);
    assert_eq!(fs::read(&target)?, b"third\n");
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
    let context = support::running();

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
    let context = support::running();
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
/// `test_write_atomic_unencodable_discards_temp` hold, and that the failure
/// reads as Python's `OSError` of the step that failed: one whose temporary
/// file cannot be made, in a folder that takes no new file, which names the
/// temporary file; one that fails after its temporary file is written, at a
/// link that leads to itself, which names the file; and one whose rename
/// fails, over a folder that holds a file, which names both.
#[test_case(Fault::ReadOnly; "the temporary file cannot be made")]
#[test_case(Fault::Loop; "the file cannot be asked for its mode")]
#[test_case(Fault::Folder; "the rename fails")]
fn a_write_that_fails_leaves_no_temp_file(fault: Fault) -> TestResult {
    let guard = TempDir::new()?;
    let folder = guard.path();
    let target = folder.join("page.md");
    match fault {
        Fault::ReadOnly => fs::set_permissions(folder, fs::Permissions::from_mode(0o555))?,
        Fault::Loop => unix::fs::symlink("page.md", &target)?,
        Fault::Folder => {
            fs::create_dir(&target)?;
            File::create(target.join("kept"))?;
        }
    }
    let before = names(folder)?;

    let written = filesystem::write_atomic(&target, b"updated\n", support::running());
    fs::set_permissions(folder, fs::Permissions::from_mode(0o755))?;
    let failure = written.expect_err("the write should fail");
    let message = failure.to_string();
    let staged = format!("'{}/.page.md.", folder.display());
    let file = format!("'{}'", target.display());
    match fault {
        Fault::ReadOnly => {
            assert!(
                matches!(failure, WriteAtomicError::Os { .. }),
                "{failure:?}"
            );
            let named = message
                .strip_prefix("[Errno 13] Permission denied: ")
                .and_then(|named| named.strip_prefix(staged.as_str()));
            assert_eq!(named.map(str::len), Some("12345678'".len()), "{message}");
        }
        Fault::Loop => {
            assert!(
                matches!(failure, WriteAtomicError::Os { ref path, .. } if *path == target),
                "{failure:?}"
            );
            let named = format!("] Too many levels of symbolic links: {file}");
            assert!(message.ends_with(&named), "{message}");
        }
        Fault::Folder => {
            assert!(
                matches!(failure, WriteAtomicError::Replace { ref to, .. } if *to == target),
                "{failure:?}"
            );
            let named = message
                .strip_prefix("[Errno 21] Is a directory: ")
                .and_then(|named| named.strip_prefix(staged.as_str()))
                .and_then(|named| named.strip_suffix(format!("' -> {file}").as_str()));
            assert_eq!(named.map(str::len), Some("12345678".len()), "{message}");
        }
    }
    assert_eq!(names(folder)?, before);
    Ok(())
}

/// Checks that a write the run is asked to stop leaves the file as it was
/// and no temporary file, as an interrupt leaves v1's.
#[test]
fn an_interrupted_write_leaves_no_temp_file() -> TestResult {
    let folder = TempDir::new()?;
    let target = folder.path().join("page.md");
    filesystem::write_atomic(&target, b"original\n", support::running())?;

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
    /// The file's folder takes no new file.
    ReadOnly,
    /// The file's path holds a link that leads to itself.
    Loop,
    /// The file's path holds a folder that holds a file.
    Folder,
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
