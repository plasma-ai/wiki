//! The writer of a plan, v1's `_apply_plan`: each file the plan changes is
//! read again and written, one file after the other, in v1's order.
//!
//! The writer reads a file again just before it writes it. A file that holds
//! the planned text by then is left as it is, silently. A file that holds
//! any other text than the one the plan read is left as it is with a
//! notice, and the next run plans it from what it then holds. That order
//! matters: an edit that lands on the planned text draws no notice. An
//! existing file can still change between this read and its replacement.
//!
//! A file is stamped as it is written, and only where the write changes
//! its text: a write that only takes carriage returns out leaves the stamp
//! the file holds, and so does a write of a text with no closed block.
//! Neither the plan nor `update`'s restamp changes a block the plan reports
//! as malformed, so only a block the plan read as well formed is stamped.
//!
//! The writes are serial, so a write that fails leaves every file before
//! it written and no file after it touched, and each write is whole or not
//! at all. The last read and `filesystem::write_managed` use the same open
//! folder. A link that takes its name cannot redirect either operation.
//!
//! A file the plan changes nothing of is not read again, where v1 reads
//! every planned file: another process's change to one during the run draws
//! no notice and is kept, an outcome under a concurrent edit.

use std::borrow::Cow;
use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;

use crate::context::Context;
use crate::context::Interrupted;
use crate::filesystem;
use crate::filesystem::WriteAtomicError;
use crate::notice::Notice;
use crate::plan::Kept;
use crate::plan::Plan;
use crate::plan::Source;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::stamp::StampError;

/// The failure of [`apply`] and [`write_file`], where v1's `_apply_plan`
/// raises.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    /// A file cannot be read again, or its bytes are not UTF-8.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// The stamp of a write cannot be written.
    #[error(transparent)]
    Stamp(#[from] StampError),
    /// A write fails while the file's folder is there.
    #[error(transparent)]
    Write(WriteAtomicError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// What the writer did with one file of a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "a skipped file is for the caller to report"]
pub enum WriteOutcome {
    /// The file holds the planned text, with no carriage return in its
    /// bytes, and is left as it is.
    Unchanged,
    /// The file or a folder on its path changed, so the writer leaves it
    /// alone. `update` says so with [`Notice::WriteSkip`].
    Skipped,
    /// The folder for a new file is gone, so the write has nowhere to land.
    Dropped,
    /// The file is written.
    Written,
}

/// Writes each file `plan` changes below the wiki's root `root`, as v1's
/// `_apply_plan` does, and returns the files written, in the order they
/// were written: v1's order, every page and then every index, each folder
/// after the folders below it.
///
/// Each file is written as [`write_file`] writes one. A file that changed
/// since the plan read it is left as it is, with a [`Notice::WriteSkip`] in
/// the [`Run`]. The run is asked whether to stop before each file.
///
/// # Errors
///
/// Returns the failure of the first file whose write fails, each described
/// at [`ApplyError`]. The files written before it stay written, and no file
/// after it is read or written. The notices emitted before it stay in the
/// [`Run`].
pub fn apply(root: &Path, plan: &Plan, context: Context<'_>) -> Run<Vec<RelativePath>, ApplyError> {
    let mut notices = Vec::new();
    let mut written = Vec::new();
    let result = applied(root, plan, context, &mut notices, &mut written).map(|()| written);
    Run { result, notices }
}

/// Writes one file of a plan, `path` below the wiki's root `root`, whose
/// texts are `kept`, under the stamp `now`, as one turn of v1's
/// `_apply_plan` does, and returns what was done with it.
///
/// The file is read again, once, its text and its bytes together. Where it
/// holds the planned text and no carriage return, it is left as it is.
/// Else, where its text is not the text the plan read, it is left as it is,
/// for the caller to say so. Else it is written, whole or not at all, with
/// the mode it has. A file that is gone reads as no text, so a new file is
/// written only where none has appeared, and a file deleted since the plan
/// is not made again. A link in place of the file or one of its folders
/// counts as a change and is skipped without following it.
///
/// The text written is the planned text. Where that is not the text the
/// file holds, its closed block is stamped `now` first, then put in order
/// and stripped of its stray blank lines, as the next run's repair would
/// leave it: the stamp may drop the alias that kept the block's order, or
/// close the quote that kept a blank line as content.
///
/// A new file whose folder is gone has nowhere to land. Its write is
/// dropped. An existing file that disappears counts as a change instead.
///
/// # Errors
///
/// Returns [`ApplyError::Read`] where the file cannot be read again, a file
/// that is a folder by then among them, or holds bytes that are not UTF-8,
/// which names the file; [`ApplyError::Stamp`] where the stamp cannot be
/// written; [`ApplyError::Write`] where the write fails while the file's
/// folder is there; and [`ApplyError::Interrupted`] where `context` asks
/// the run to stop before the file is replaced. The file is left as it was
/// in each case.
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
    let parent = match read::open_parent(root, relative) {
        Ok(parent) => parent,
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Ok(WriteOutcome::Skipped);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(if kept.baseline().is_some() {
                WriteOutcome::Skipped
            } else {
                WriteOutcome::Dropped
            });
        }
        Err(error) => {
            return Err(ReadError::Os {
                path: root.join(relative),
                error,
            }
            .into());
        }
    };
    let planned = kept.text();
    let Source {
        text: current,
        crlf,
    } = match read::read_source_at(root, path, &parent) {
        // A link that took a file's name after planning is a concurrent
        // edit. Leave it in place without reading its target.
        Err(ReadError::IndexLink { .. }) => return Ok(WriteOutcome::Skipped),
        Err(ReadError::Os { error, .. }) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Ok(WriteOutcome::Skipped);
        }
        result => result?,
    };
    let unchanged = current.as_deref() == Some(planned);
    // This check comes before the next, so a file another process has
    // already given the planned text is left without a notice.
    if unchanged && !crlf {
        return Ok(WriteOutcome::Unchanged);
    }
    if current.as_deref() != kept.baseline() {
        return Ok(WriteOutcome::Skipped);
    }
    // A write that only takes carriage returns out writes the text the
    // file holds, and is not stamped.
    let text = if unchanged {
        Cow::Borrowed(planned)
    } else {
        stamped(planned, now)?
    };
    land(
        &parent,
        &root.join(relative),
        text.as_bytes(),
        current.is_none(),
        context,
    )
}

/// Writes the files of `plan` as [`apply`] does, keeping the notices and
/// completed writes even if a later write fails.
pub(crate) fn applied(
    root: &Path,
    plan: &Plan,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
    written: &mut Vec<RelativePath>,
) -> Result<(), ApplyError> {
    // Only the files the plan changes are read again: v1 reads every
    // planned file, and says of one another process changed since the plan
    // that it skipped it, where this pass leaves the file unread and says
    // nothing.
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

/// Returns the planned text `planned` as a write that changes a file's
/// text leaves it: its closed frontmatter block stamped `now`, put in
/// order and stripped of its stray blank lines, before the rest of the
/// text. A text with no closed block is returned as it is.
fn stamped<'t>(planned: &'t str, now: &str) -> Result<Cow<'t, str>, StampError> {
    let (Some(block), _) = wiki_format::parse_page(planned) else {
        return Ok(Cow::Borrowed(planned));
    };
    // The order and the strip come after the stamp, since it is the stamp
    // that can make either change the block.
    let stamped = block.restamp_updated(now)?.order().strip_blank_lines();
    let rest = &planned[block.as_str().len()..];
    Ok(Cow::Owned(format!("{}{rest}", stamped.as_str())))
}

/// Skips a claimed name or a replacement that is no longer a regular file.
/// Report a vanished folder just as when opening it before the last read.
fn land(
    parent: &OwnedFd,
    file: &Path,
    bytes: &[u8],
    creating: bool,
    context: Context<'_>,
) -> Result<WriteOutcome, ApplyError> {
    let failure = match filesystem::write_managed(parent, file, bytes, creating, context) {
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
        Ok(if creating {
            WriteOutcome::Dropped
        } else {
            WriteOutcome::Skipped
        })
    } else {
        Err(ApplyError::Write(failure))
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
            land(&parent, &page, b"after", false, context)?,
            WriteOutcome::Written
        );
        assert_eq!(
            land(&parent, &index, b"claimed", true, context)?,
            WriteOutcome::Written
        );
        assert_eq!(
            land(&parent, &index, b"planned", true, context)?,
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
            land(&parent, &page, b"text", false, context)?,
            WriteOutcome::Skipped
        );
        File::create(&file)?;
        assert_eq!(
            land(&parent, &page, b"text", true, context)?,
            WriteOutcome::Dropped
        );

        let occupied = top.path().join("page.md");
        let parent = read::open_parent(top.path(), Path::new("page.md"))?;
        fs::create_dir(&occupied)?;
        assert_eq!(
            land(&parent, &occupied, b"text", false, context)?,
            WriteOutcome::Skipped
        );
        assert!(occupied.is_dir());
        assert_eq!(fs::read_dir(top.path())?.count(), 2);
        Ok(())
    }
}
