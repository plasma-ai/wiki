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
//! at all ([`filesystem::write_atomic`] for replacements and
//! [`filesystem::write_new`] for new files).
//!
//! A file the plan changes nothing of is not read again, where v1 reads
//! every planned file: another process's change to one during the run draws
//! no notice and is kept, an outcome under a concurrent edit.

use std::borrow::Cow;
use std::io;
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
    /// The file holds another text than the one the plan read, and is left
    /// as it is: `update` says so, with [`Notice::WriteSkip`].
    Skipped,
    /// The file's folder is gone, so the write has nowhere to land, and is
    /// dropped.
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
    let result = applied(root, plan, context, &mut notices);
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
/// is not made again.
///
/// The text written is the planned text. Where that is not the text the
/// file holds, its closed block is stamped `now` first, then put in order
/// and stripped of its stray blank lines, as the next run's repair would
/// leave it: the stamp may drop the alias that kept the block's order, or
/// close the quote that kept a blank line as content.
///
/// A write that finds the file's folder gone is dropped, and so is any
/// other failed write once the folder is no folder: the next run plans the
/// tree as it then stands.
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
    let planned = kept.text();
    let Source {
        text: current,
        crlf,
    } = match read::read_source(root, path) {
        // A link that took an index's name after planning is a concurrent
        // edit. Leave it in place without reading its target.
        Err(ReadError::IndexLink { .. }) => return Ok(WriteOutcome::Skipped),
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
        &root.join(path.as_str()),
        text.as_bytes(),
        current.is_none(),
        context,
    )
}

/// Writes the files of `plan` as [`apply`] does, and pushes each notice
/// onto `notices` as it is emitted.
fn applied(
    root: &Path,
    plan: &Plan,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<RelativePath>, ApplyError> {
    let mut written = Vec::new();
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
    Ok(written)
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

/// Skips a new file if another writer took its name after the last read.
/// A missing file or a write failure after the folder vanishes drops the write.
fn land(
    file: &Path,
    bytes: &[u8],
    creating: bool,
    context: Context<'_>,
) -> Result<WriteOutcome, ApplyError> {
    let result = if creating {
        filesystem::write_new(file, bytes, context)
    } else {
        filesystem::write_atomic(file, bytes, context).map(|()| true)
    };
    let failure = match result {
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
    if missing || !file.parent().is_some_and(Path::is_dir) {
        Ok(WriteOutcome::Dropped)
    } else {
        Err(ApplyError::Write(failure))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::fs::File;
    use std::sync::atomic::AtomicBool;

    use tempfile::TempDir;

    use super::*;

    /// The stamp of the tests' writes.
    const NOW: &str = "2026-01-02T03:04:05Z";

    /// Two writers both planned a new index. Only the first may claim it.
    #[test]
    fn a_second_create_leaves_the_first_index_intact() -> anyhow::Result<()> {
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);
        let top = TempDir::new()?;
        let path = top.path().join("_index.md");
        assert_eq!(
            land(&path, b"# Mine\n", true, context)?,
            WriteOutcome::Written
        );
        assert_eq!(
            land(&path, b"# Other\n", true, context)?,
            WriteOutcome::Skipped
        );
        assert_eq!(fs::read(path)?, b"# Mine\n");
        assert_eq!(fs::read_dir(top.path())?.count(), 1);
        Ok(())
    }

    /// Checks that a failed write is dropped once the file's folder is no
    /// folder, whatever the failure, and ends the run while the folder is
    /// there, as a write asked to stop does, and that none leaves a
    /// temporary file.
    #[test]
    fn a_failed_write_is_dropped_once_the_folder_is_no_folder() -> anyhow::Result<()> {
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);
        let top = TempDir::new()?;
        // The folder is a file, so the temporary file cannot be made, and
        // not for a missing name.
        File::create(top.path().join("folder"))?;
        let landed = land(&top.path().join("folder/page.md"), b"text\n", true, context)?;
        assert_eq!(landed, WriteOutcome::Dropped);
        // The folder is gone.
        let landed = land(&top.path().join("gone/page.md"), b"text\n", false, context)?;
        assert_eq!(landed, WriteOutcome::Dropped);
        // The folder is there, and the file's place holds a folder with a
        // file in it, which no rename replaces.
        fs::create_dir_all(top.path().join("page.md/held"))?;
        let landed = land(&top.path().join("page.md"), b"text\n", false, context);
        assert!(
            matches!(
                landed,
                Err(ApplyError::Write(WriteAtomicError::Replace { .. }))
            ),
            "{landed:?}"
        );
        // The run is asked to stop before the file is replaced.
        let stopped = AtomicBool::new(true);
        let landed = land(
            &top.path().join("new.md"),
            b"text\n",
            true,
            Context::new(&stopped),
        );
        assert!(
            matches!(landed, Err(ApplyError::Interrupted(_))),
            "{landed:?}"
        );
        let names = fs::read_dir(top.path())?.collect::<Result<Vec<_>, _>>()?;
        assert_eq!(names.len(), 2, "{names:?}");
        Ok(())
    }

    /// Checks the text a stamped write leaves: the block stamped, then put
    /// in order and stripped, and a text with no closed block as it is.
    #[test]
    fn a_stamp_orders_and_strips_the_block_it_stamps() -> anyhow::Result<()> {
        // The alias keeps the block's order until the stamp replaces it.
        let aliased = "---\nname: page\ncreated: &when 2025-01-01T00:00:00Z\nupdated: *when\ndesc: A page.\n---\n\n# page\n";
        assert_eq!(
            stamped(aliased, NOW)?,
            "---\nname: page\ndesc: A page.\ncreated: &when 2025-01-01T00:00:00Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# page\n"
        );
        // The open quote keeps the blank line as content until the stamp
        // replaces it.
        let quoted = "---\nname: page\nupdated: \"2025\ndesc: A page.\n\nextra: 1\n---\n\n# page\n";
        assert_eq!(
            stamped(quoted, NOW)?,
            "---\nname: page\ndesc: A page.\nextra: 1\nupdated: 2026-01-02T03:04:05Z\n---\n\n# page\n"
        );
        // The line of byte order marks above the stamp stays in place.
        let marked = "---\n\u{feff}\u{feff}\u{feff}\nupdated: 2025-01-01T00:00:00Z\n---\n";
        assert_eq!(
            stamped(marked, NOW)?,
            marked.replace("2025-01-01T00:00:00Z", NOW)
        );
        let unclosed = "---\nname: page\nupdated: 2025-01-01T00:00:00Z\n";
        assert!(matches!(stamped(unclosed, NOW)?, Cow::Borrowed(text) if text == unclosed));
        let bare = "# page\n\nupdated: 2025-01-01T00:00:00Z\n";
        assert!(matches!(stamped(bare, NOW)?, Cow::Borrowed(text) if text == bare));
        Ok(())
    }
}
