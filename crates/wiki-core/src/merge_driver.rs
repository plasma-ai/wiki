//! Registration of Git's `wiki` merge driver and its `.gitattributes` rules.
//!
//! Other tools match the exact driver command and mapping lines.

use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::codec;
use wiki_pytext::path;

use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::filesystem::WriteAtomicError;
use crate::git;
use crate::git::Git;
use crate::git::Input;
use crate::git::IrregularInput;
use crate::merge_driver::attributes::Attributes;

mod attributes;

const DRIVER_NAME: &str = "wiki merge (auto-resolve generated sections)";

/// The registered command, with a labeled text merge when `wiki` is off `PATH`.
pub const DRIVER: &str = "if command -v wiki >/dev/null 2>&1; then wiki _merge %O %A %B %L %P; \
    else git merge-file -L ours -L base -L theirs --marker-size=%L %A %O %B; fi";

/// The repository-wide rule for indexes.
pub const INDEX_ATTRIBUTES: [&str; 2] = ["# Wiki index merge driver", "**/_index.md merge=wiki"];

/// The page rule, scoped to the wiki root.
pub const PAGE_ATTRIBUTES: [&str; 2] = ["# Wiki page merge driver", "*.md merge=wiki"];

/// A failure to configure the merge driver.
#[derive(Debug, thiserror::Error)]
pub enum MergeDriverError {
    /// Git could not set a configuration key.
    #[error(
        "git {} failed (exit {code}): {}",
        .args.join(" "),
        path::py_repr(Path::new(OsStr::from_bytes(.stderr)))
    )]
    Config {
        /// The arguments of the failed call.
        args: Vec<String>,
        /// The exit code, or -1 if unavailable.
        code: i32,
        /// Standard error with surrounding whitespace removed.
        stderr: Vec<u8>,
    },
    /// Git could not run.
    #[error(transparent)]
    Git(RunChildError),
    /// An attributes file could not be read.
    #[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
    Read {
        /// The file.
        path: PathBuf,
        /// The underlying read error.
        error: io::Error,
    },
    /// A Git input is not a regular file.
    #[error("Cannot read {shown} (not a regular file).")]
    NotFile {
        /// The file as named in the diagnostic.
        shown: String,
    },
    /// A symlink occupies the attributes path. Git ignores the link, and
    /// replacing it would copy its target's contents into the working tree.
    #[error("Cannot read {shown} (a symlink).")]
    Link {
        /// The file as named in the diagnostic.
        shown: String,
    },
    /// An attributes file could not be written.
    #[error(transparent)]
    Write(WriteAtomicError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

impl From<IrregularInput> for MergeDriverError {
    fn from(irregular: IrregularInput) -> Self {
        Self::NotFile {
            shown: irregular.shown,
        }
    }
}

from_interruptible!(MergeDriverError, RunChildError, Git);
from_interruptible!(MergeDriverError, WriteAtomicError, Write);

/// The repository and the attributes files checked before setup begins.
#[derive(Debug)]
pub struct Wiring {
    repo: PathBuf,
    files: Vec<Attributes>,
}

/// Configures the driver for the wiki at `path` and returns a warning per skipped file.
///
/// Indexes use the repository's attributes file. Pages use the wiki's own
/// file so the rule leaves other Markdown alone. At the repository root
/// both rules share one file. Setup writes the working tree without staging
/// changes. Outside a repository it does nothing.
///
/// # Errors
///
/// Returns the errors of [`read_wiring`] and [`write_wiring`].
///
/// # Panics
///
/// Panics if [`read_wiring`] does.
pub fn configure(
    git: &Git,
    path: &Path,
    context: Context<'_>,
) -> Result<Vec<String>, MergeDriverError> {
    let wiring = read_wiring(git, path, context)?;
    write_wiring(git, wiring.as_ref(), context)
}

/// Checks the attributes files before `init` or `config` makes its first write.
///
/// The wiki may not exist yet, so query Git from the nearest existing
/// folder. Outside a repository this returns `None`. If Git finds a
/// repository but cannot locate the wiki within it, only register the
/// driver.
///
/// # Errors
///
/// Returns [`MergeDriverError::Git`] if Git cannot run, [`MergeDriverError::Read`],
/// [`MergeDriverError::NotFile`] or [`MergeDriverError::Link`] for an unreadable
/// or unsafe attributes file, or [`MergeDriverError::Interrupted`] on cancellation.
///
/// # Panics
///
/// Panics if neither `path` nor any of its ancestors is an accessible folder.
pub fn read_wiring(
    git: &Git,
    path: &Path,
    context: Context<'_>,
) -> Result<Option<Wiring>, MergeDriverError> {
    let start = git::existing_ancestor(path);
    let rev_parse = |flag| -> Result<Option<PathBuf>, RunChildError> {
        let output = git.stdout(start, &["rev-parse", flag], None, context)?;
        Ok(output.map(|bytes| {
            // A folder name may end in whitespace, even a newline.
            let path = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
            PathBuf::from(OsStr::from_bytes(path))
        }))
    };
    let Some(repo) = rev_parse("--show-toplevel")? else {
        return Ok(None);
    };
    // Git knows the prefix even through symlinks and case aliases.
    let files = match rev_parse("--show-prefix")? {
        None => Vec::new(),
        Some(prefix) if prefix.as_os_str().is_empty() && start == path => {
            vec![Attributes::new(
                &repo,
                0,
                &[INDEX_ATTRIBUTES, PAGE_ATTRIBUTES],
            )]
        }
        Some(prefix) => {
            let depth = prefix.components().count()
                + path
                    .strip_prefix(start)
                    .map_or(0, |below| below.components().count());
            vec![
                Attributes::new(&repo, depth, &[INDEX_ATTRIBUTES]),
                Attributes::new(path, 0, &[PAGE_ATTRIBUTES]),
            ]
        }
    };
    for file in &files {
        file.read()?;
    }
    Ok(Some(Wiring { repo, files }))
}

/// Registers the driver locally and adds missing rules to the current files.
///
/// Rereads each file so setup preserves edits made after [`read_wiring`].
/// Returns a warning per skipped file, or an empty list outside a repository.
///
/// # Errors
///
/// Returns [`MergeDriverError::Config`] if Git rejects a key,
/// [`MergeDriverError::Write`] if an attributes file cannot be written,
/// or the read, Git and interruption errors of [`read_wiring`].
pub fn write_wiring(
    git: &Git,
    wiring: Option<&Wiring>,
    context: Context<'_>,
) -> Result<Vec<String>, MergeDriverError> {
    let Some(wiring) = wiring else {
        return Ok(Vec::new());
    };
    set(git, &wiring.repo, "merge.wiki.name", DRIVER_NAME, context)?;
    set(git, &wiring.repo, "merge.wiki.driver", DRIVER, context)?;
    let mut skipped = Vec::new();
    for file in &wiring.files {
        skipped.extend(file.append(git, context)?);
    }
    Ok(skipped)
}

/// Rejects FIFOs that would block Git or setup while reading attributes.
///
/// Checks the folders between the repository root and `path`, the
/// repository's `info/attributes` and the user's global file. The wiki
/// need not exist yet. Outside a repository the check does nothing.
///
/// # Errors
///
/// Returns [`MergeDriverError::NotFile`] for a FIFO, [`MergeDriverError::Git`]
/// if Git cannot run, or [`MergeDriverError::Interrupted`] on cancellation.
pub fn refuse_irregular_attributes(
    git: &Git,
    path: &Path,
    context: Context<'_>,
) -> Result<(), MergeDriverError> {
    refuse_irregular(git, path, Input::Attributes, context)
}

/// Rejects FIFOs that would block `git status` while reading ignore rules.
///
/// Checks the same folders as [`refuse_irregular_attributes`], plus
/// `info/exclude` and the user's global ignore file.
///
/// # Errors
///
/// Returns the errors of [`refuse_irregular_attributes`].
pub fn refuse_irregular_ignores(
    git: &Git,
    path: &Path,
    context: Context<'_>,
) -> Result<(), MergeDriverError> {
    refuse_irregular(git, path, Input::Ignores, context)
}

fn refuse_irregular(
    git: &Git,
    path: &Path,
    kind: Input,
    context: Context<'_>,
) -> Result<(), MergeDriverError> {
    git.inputs(path, true, context)?
        .refuse(kind, &[] as &[&[u8]], true)?;
    Ok(())
}

fn set(
    git: &Git,
    repo: &Path,
    key: &str,
    value: &str,
    context: Context<'_>,
) -> Result<(), MergeDriverError> {
    let args = ["config", key, value];
    let finished = git.run(repo, &args, None, context)?;
    if finished.as_ref().is_some_and(|call| call.status.success()) {
        return Ok(());
    }
    let (code, stderr) = finished.map_or((-1, Vec::new()), |call| {
        (
            call.status.code().unwrap_or(-1),
            git::strip(&call.stderr).to_vec(),
        )
    });
    Err(MergeDriverError::Config {
        args: args.map(str::to_owned).to_vec(),
        code,
        stderr,
    })
}
