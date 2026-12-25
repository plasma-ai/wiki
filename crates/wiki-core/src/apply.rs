//! Serial publication of the changes in a plan.
//!
//! Only files slated to change are read again. The last read and the
//! replacement use the same open parent folder so a symlink cannot redirect
//! either operation. Each replacement is atomic, though an editor can still
//! change the file between the last read and the replacement.

use std::borrow::Cow;
use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;

use crate::context::Context;
use crate::context::Interrupted;
use crate::filesystem;
use crate::filesystem::ManagedWrite;
use crate::filesystem::WriteAtomicError;
use crate::notice::Notice;
use crate::plan::Kept;
use crate::plan::Plan;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::stamp::StampError;

/// A failure while applying a plan.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    /// A file cannot be read again, or its bytes are not UTF-8.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// The frontmatter cannot be stamped.
    #[error(transparent)]
    Stamp(#[from] StampError),
    /// The write fails while the parent folder still exists.
    #[error(transparent)]
    Write(WriteAtomicError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// The outcome of writing one planned file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "a skipped file is for the caller to report"]
pub enum WriteOutcome {
    /// The file already has the planned text and line endings.
    Unchanged,
    /// The file or a folder on its path changed. [`apply`] reports a [`Notice::WriteSkip`].
    Skipped,
    /// The parent folder of a planned new file disappeared.
    Dropped,
    /// The file is written.
    Written,
}

/// Applies a plan and returns the paths written, in order.
///
/// Pages precede indexes, and child indexes precede their parents. The
/// writer checks for interruption before each call to [`write_file`] and
/// reports concurrent edits with [`Notice::WriteSkip`].
///
/// # Errors
///
/// Stops at the first [`ApplyError`]. Earlier writes and notices stand.
/// No later file is read or written.
pub fn apply(root: &Path, plan: &Plan, context: Context<'_>) -> Run<Vec<RelativePath>, ApplyError> {
    Run::collect(|notices| {
        let mut written = Vec::new();
        write_changes(root, plan, context, notices, &mut written)?;
        Ok(written)
    })
}

/// Writes a planned file if it still matches the baseline in `kept`.
///
/// An edit that already matches the planned text and line endings counts
/// as [`WriteOutcome::Unchanged`]. Other concurrent edits, deletions and
/// symlinks are skipped. A new file requires a vacant name. If its folder
/// disappears, the writer drops the creation silently.
///
/// Replacements preserve access permissions. A change in text stamps the
/// closed frontmatter block with `now`. Normalizing line endings alone
/// preserves the stamp.
///
/// # Errors
///
/// Returns [`ApplyError::Read`] for an unreadable file, directory or invalid
/// UTF-8, [`ApplyError::Stamp`] if the block cannot be stamped,
/// [`ApplyError::Write`] if publication fails in an existing folder, or
/// [`ApplyError::Interrupted`] if stopped before publication. The file
/// stays intact on failure.
pub fn write_file(
    root: &Path,
    path: &RelativePath,
    kept: &Kept,
    now: &str,
    context: Context<'_>,
) -> Result<WriteOutcome, ApplyError> {
    let relative = Path::new(path.as_str());
    if path.is_root() {
        return Err(ReadError::NotFile {
            path: relative.to_path_buf(),
        }
        .into());
    }
    let write = match kept.baseline() {
        Some(_) => ManagedWrite::Replace,
        None => ManagedWrite::Create,
    };
    let parent = match read::open_parent(root, relative) {
        Ok(parent) => parent,
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Ok(WriteOutcome::Skipped);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(missing_parent(write));
        }
        Err(error) => {
            return Err(ReadError::Os {
                path: root.join(relative),
                error,
            }
            .into());
        }
    };
    let source = match read::read_source_at(root, path, &parent) {
        Err(ReadError::IndexLink { .. }) => return Ok(WriteOutcome::Skipped),
        Err(ReadError::Os { error, .. }) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Ok(WriteOutcome::Skipped);
        }
        result => result?,
    };
    let current = source.text.as_deref();
    let planned = kept.text();
    let matches_plan = current == Some(planned);
    // Another writer may have applied this change already.
    if matches_plan && !source.crlf {
        return Ok(WriteOutcome::Unchanged);
    }
    if current != kept.baseline() {
        return Ok(WriteOutcome::Skipped);
    }
    let text = if matches_plan {
        Cow::Borrowed(planned)
    } else {
        stamped(planned, now)?
    };
    publish(
        &parent,
        &root.join(relative),
        text.as_bytes(),
        write,
        context,
    )
}

/// Records completed writes even on failure so `update` can report them.
pub(crate) fn write_changes(
    root: &Path,
    plan: &Plan,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
    written: &mut Vec<RelativePath>,
) -> Result<(), ApplyError> {
    for (path, kept) in plan.changes() {
        context.check_interrupt()?;
        match write_file(root, path, kept, plan.now(), context)? {
            WriteOutcome::Unchanged | WriteOutcome::Dropped => {}
            WriteOutcome::Skipped => notices.push(Notice::WriteSkip {
                path: path.as_str().to_owned(),
            }),
            WriteOutcome::Written => written.push(path.clone()),
        }
    }
    Ok(())
}

fn stamped<'t>(planned: &'t str, now: &str) -> Result<Cow<'t, str>, StampError> {
    let (Some(block), _) = wiki_format::parse_page(planned) else {
        return Ok(Cow::Borrowed(planned));
    };
    // A stamp can drop an alias that fixed the field order or close a
    // quote that made a blank line part of a value.
    let stamped = block.restamp_updated(now)?.order().strip_blank_lines();
    let rest = &planned[block.as_str().len()..];
    Ok(Cow::Owned(format!("{}{rest}", stamped.as_str())))
}

fn publish(
    parent: &OwnedFd,
    file: &Path,
    bytes: &[u8],
    write: ManagedWrite,
    context: Context<'_>,
) -> Result<WriteOutcome, ApplyError> {
    let failure = match filesystem::write_managed(parent, file, bytes, write, context) {
        Ok(true) => return Ok(WriteOutcome::Written),
        Ok(false) => return Ok(WriteOutcome::Skipped),
        Err(failure) => failure,
    };
    let missing = match &failure {
        WriteAtomicError::Interrupted(interrupted) => {
            return Err(ApplyError::Interrupted(*interrupted));
        }
        WriteAtomicError::Os { error, .. }
        | WriteAtomicError::Write { error }
        | WriteAtomicError::Replace { error, .. } => error.kind() == io::ErrorKind::NotFound,
    };
    if missing || rustix::fs::fstat(parent).is_ok_and(|stat| stat.st_nlink == 0) {
        Ok(missing_parent(write))
    } else {
        Err(ApplyError::Write(failure))
    }
}

/// A missing folder drops a creation, but losing an existing file is an edit.
fn missing_parent(write: ManagedWrite) -> WriteOutcome {
    match write {
        ManagedWrite::Create => WriteOutcome::Dropped,
        ManagedWrite::Replace => WriteOutcome::Skipped,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::fs::File;
    use std::io::Write as _;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::AtomicBool;

    use tempfile::TempDir;

    use super::*;

    /// Checks that a redirected folder receives neither a replacement nor a new index.
    #[test]
    fn the_last_read_and_both_writes_use_the_open_folder() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let root = top.path().join("wiki");
        let folder = root.join("notes");
        let moved = root.join("moved");
        let outside = top.path().join("outside");
        fs::create_dir_all(&folder)?;
        fs::create_dir(&outside)?;
        let page = folder.join("page.md");
        let index = folder.join("_index.md");
        File::create(&page)?.write_all(b"before")?;
        File::create(outside.join("page.md"))?.write_all(b"outside")?;
        let path = RelativePath::new("notes/page.md")?;
        let parent = read::open_parent(&root, Path::new(path.as_str()))?;
        fs::rename(&folder, &moved)?;
        symlink(&outside, &folder)?;
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);

        let source = read::read_source_at(&root, &path, &parent)?;
        assert_eq!(source.text.as_deref(), Some("before"));
        assert_eq!(
            publish(&parent, &page, b"after", ManagedWrite::Replace, context)?,
            WriteOutcome::Written
        );
        assert_eq!(
            publish(&parent, &index, b"claimed", ManagedWrite::Create, context)?,
            WriteOutcome::Written
        );
        assert_eq!(
            publish(&parent, &index, b"planned", ManagedWrite::Create, context)?,
            WriteOutcome::Skipped
        );
        assert_eq!(fs::read(moved.join("page.md"))?, b"after");
        assert_eq!(fs::read(moved.join("_index.md"))?, b"claimed");
        assert_eq!(fs::read_dir(&moved)?.count(), 2);
        assert_eq!(fs::read(outside.join("page.md"))?, b"outside");
        assert_eq!(fs::read_dir(&outside)?.count(), 1);
        Ok(())
    }

    /// A lost folder drops only a new file. Report a missing or replaced page.
    #[test]
    fn a_failure_after_the_last_read_depends_on_the_parent() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let file = top.path().join("folder");
        let page = file.join("page.md");
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);

        fs::create_dir(&file)?;
        let parent = read::open_parent(top.path(), Path::new("folder/page.md"))?;
        fs::remove_dir(&file)?;
        assert_eq!(
            publish(&parent, &page, b"text", ManagedWrite::Replace, context)?,
            WriteOutcome::Skipped
        );
        File::create(&file)?;
        assert_eq!(
            publish(&parent, &page, b"text", ManagedWrite::Create, context)?,
            WriteOutcome::Dropped
        );

        let occupied = top.path().join("page.md");
        let parent = read::open_parent(top.path(), Path::new("page.md"))?;
        fs::create_dir(&occupied)?;
        assert_eq!(
            publish(&parent, &occupied, b"text", ManagedWrite::Replace, context)?,
            WriteOutcome::Skipped
        );
        assert!(occupied.is_dir());
        assert_eq!(fs::read_dir(top.path())?.count(), 2);
        Ok(())
    }
}
