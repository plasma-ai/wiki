//! What readers and competing writers see when the engine publishes a file.

use std::fs;
use std::fs::File;
use std::io;
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::filesystem;
use wiki_core::filesystem::WriteAtomicError;

use crate::support;
use crate::support::TestResult;

/// Checks that replacement preserves the mode and readers with the old file see all its bytes.
#[test_case(0o600; "private")]
#[test_case(0o644; "shared")]
#[test_case(0o444; "read only")]
fn a_reader_keeps_the_original_across_a_replacement(mode: u32) -> TestResult {
    let top = TempDir::new()?;
    let file = top.path().join(".gitattributes");
    let before = b"# caf\xe9\r\n*.png binary\r\n";
    let after = b"# caf\xe9\r\n*.png binary\r\n*.md text";
    let context = support::running();
    filesystem::write_atomic(&file, before, context)?;
    let mut reader = File::open(&file)?;
    let reference = File::create(top.path().join("new"))?;
    assert_eq!(reader.metadata()?.mode(), reference.metadata()?.mode());
    reader.set_permissions(fs::Permissions::from_mode(mode))?;

    filesystem::write_atomic(&file, after, context)?;
    let mut original = Vec::new();
    reader.read_to_end(&mut original)?;
    assert_eq!(original, before);
    assert_eq!(fs::read(&file)?, after);
    assert_eq!(fs::metadata(&file)?.mode() & 0o777, mode);
    assert_eq!(fs::read_dir(top.path())?.count(), 2);
    Ok(())
}

/// Checks that only a vacant name can be claimed, even when a link leads nowhere.
#[test]
fn exclusive_creation_respects_both_files_and_broken_links() -> TestResult {
    let top = TempDir::new()?;
    let file = top.path().join("_index.md");
    let reference = File::create(top.path().join("new"))?;
    let context = support::running();

    assert!(filesystem::write_new(&file, b"first", context)?);
    assert_eq!(fs::metadata(&file)?.mode(), reference.metadata()?.mode());
    assert!(!filesystem::write_new(&file, b"second", context)?);
    assert_eq!(fs::read(&file)?, b"first");

    fs::remove_file(&file)?;
    symlink("missing", &file)?;
    assert!(!filesystem::write_new(&file, b"third", context)?);
    assert_eq!(fs::read_link(&file)?, Path::new("missing"));
    assert!(!top.path().join("missing").try_exists()?);
    assert_eq!(fs::read_dir(top.path())?.count(), 2);
    Ok(())
}

/// Checks that neither writer shortens the destination when its name reaches 255 bytes.
#[test_case("x"; "ASCII")]
#[test_case("語"; "multibyte")]
fn a_full_length_name_supports_creation_and_replacement(character: &str) -> TestResult {
    const NAME_MAX: usize = 255;
    let top = TempDir::new()?;
    let name = format!("{}.md", character.repeat((NAME_MAX - 3) / character.len()));
    let file = top.path().join(name);
    let context = support::running();

    filesystem::write_atomic(&file, b"first\n", context)?;
    assert_eq!(fs::read(&file)?, b"first\n");
    filesystem::write_atomic(&file, b"second\n", context)?;
    assert_eq!(fs::read(&file)?, b"second\n");
    fs::remove_file(&file)?;
    assert!(filesystem::write_new(&file, b"third\n", context)?);
    assert_eq!(fs::read(&file)?, b"third\n");
    assert_eq!(fs::read_dir(top.path())?.count(), 1);
    Ok(())
}

/// Checks that an interrupt leaves the original file, the empty slot and no temporary files.
#[test]
fn cancellation_publishes_neither_a_replacement_nor_a_creation() -> TestResult {
    let top = TempDir::new()?;
    let file = top.path().join("page.md");
    let new = top.path().join("_index.md");
    fs::write(&file, b"original")?;
    let reader = File::open(&file)?;
    let stopped = AtomicBool::new(true);
    let context = Context::new(&stopped);

    let replaced = filesystem::write_atomic(&file, b"replacement", context);
    let created = filesystem::write_new(&new, b"index", context);
    assert!(
        matches!(replaced, Err(WriteAtomicError::Interrupted(_))),
        "{replaced:?}"
    );
    assert!(
        matches!(created, Err(WriteAtomicError::Interrupted(_))),
        "{created:?}"
    );
    assert_eq!(fs::read(&file)?, b"original");
    assert_eq!(fs::metadata(&file)?.ino(), reader.metadata()?.ino());
    assert!(!new.try_exists()?);
    assert_eq!(fs::read_dir(top.path())?.count(), 1);
    Ok(())
}

/// Checks that a failure to read the destination mode names the loop and leaves it in place.
#[test]
fn a_loop_is_never_replaced() -> TestResult {
    let top = TempDir::new()?;
    let file = top.path().join("loop");
    symlink("loop", &file)?;

    let result = filesystem::write_atomic(&file, b"replacement", support::running());
    assert!(
        matches!(
            result,
            Err(WriteAtomicError::Os { ref path, ref error })
                if *path == file && error.raw_os_error() == Some(libc::ELOOP)
        ),
        "{result:?}"
    );
    assert_eq!(fs::read_link(&file)?, Path::new("loop"));
    assert_eq!(fs::read_dir(top.path())?.count(), 1);
    Ok(())
}

/// Checks that a failed replacement reports both names and discards only the temporary file.
#[test]
fn a_failed_rename_leaves_the_destination_intact() -> TestResult {
    let top = TempDir::new()?;
    let folder = top.path().join("page.md");
    fs::create_dir(&folder)?;
    fs::write(folder.join("kept"), b"keep me")?;

    let result = filesystem::write_atomic(&folder, b"replacement", support::running());
    let Err(WriteAtomicError::Replace { from, to, error }) = result else {
        anyhow::bail!("expected a failed rename, got {result:?}");
    };
    assert_eq!(error.kind(), io::ErrorKind::IsADirectory);
    assert_eq!(to, folder);
    assert_eq!(from.parent(), Some(top.path()));
    assert!(
        from.file_name()
            .is_some_and(|name| name.as_encoded_bytes().starts_with(b".page.md."))
    );
    assert!(!from.try_exists()?);
    assert_eq!(fs::read(folder.join("kept"))?, b"keep me");
    assert_eq!(fs::read_dir(top.path())?.count(), 1);
    Ok(())
}
