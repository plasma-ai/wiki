//! The wiring of git's `wiki` merge driver for the repository that holds a
//! wiki, v1's `configure_git_merge_driver`: the driver registered in the
//! repository's local config, and the `.gitattributes` lines that map files
//! to it. Other projects match these bytes, so each is v1's.

use std::ffi::OsStr;
use std::fs;
use std::fs::OpenOptions;
use std::io;
use std::io::Read as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::codec;
use wiki_pytext::path;
use wiki_pytext::text;

use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::filesystem;
use crate::filesystem::WriteAtomicError;
use crate::git;
use crate::git::Git;
use crate::git::Input;
use crate::git::IrregularInput;

/// The name the driver is registered under.
const DRIVER_NAME: &str = "wiki merge (auto-resolve generated sections)";

/// The registered driver: the wiki's merge where its command is on the
/// `PATH`, and else git's own text merge, its conflicts labeled as the
/// driver labels them.
pub const DRIVER: &str = "if command -v wiki >/dev/null 2>&1; then wiki _merge %O %A %B %L %P; \
    else git merge-file -L ours -L base -L theirs --marker-size=%L %A %O %B; fi";

/// The block that maps every index of the repository to the driver: a
/// comment and its mapping line.
pub const INDEX_ATTRIBUTES: [&str; 2] = ["# Wiki index merge driver", "**/_index.md merge=wiki"];

/// The block that maps every page of the wiki to the driver, in the wiki
/// root's own file.
pub const PAGE_ATTRIBUTES: [&str; 2] = ["# Wiki page merge driver", "*.md merge=wiki"];

/// The attributes file.
const ATTRIBUTES: &str = ".gitattributes";

/// The failure of [`configure`], in v1's words.
#[derive(Debug, thiserror::Error)]
pub enum MergeDriverError {
    /// git cannot set a key of the driver's config.
    #[error(
        "git {} failed (exit {code}): {}",
        .args.join(" "),
        path::py_repr(Path::new(OsStr::from_bytes(.stderr)))
    )]
    Config {
        /// The arguments of the failed call.
        args: Vec<String>,
        /// The status it exited with.
        code: i32,
        /// What it wrote on stderr, without the white space at either end.
        stderr: Vec<u8>,
    },
    /// git cannot be run.
    #[error(transparent)]
    Git(RunChildError),
    /// An attributes file cannot be read.
    #[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
    Read {
        /// The file.
        path: PathBuf,
        /// The error of the read.
        error: io::Error,
    },
    /// An attributes file is not a regular file, such as a FIFO, whose read
    /// would wait for a writer, in the words the settings file is refused
    /// in.
    #[error("Cannot read {shown} (not a regular file).")]
    NotFile {
        /// The file, as the refusal names it.
        shown: String,
    },
    /// An attributes file is a symlink: git reads no `.gitattributes`
    /// through a link, and the wiring would copy the link's target into the
    /// file it writes in the link's place.
    #[error("Cannot read {shown} (a symlink).")]
    Link {
        /// The file, as the refusal names it.
        shown: String,
    },
    /// An attributes file cannot be written.
    #[error(transparent)]
    Write(WriteAtomicError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// A file git reads that is a FIFO is refused in this error's words.
impl From<IrregularInput> for MergeDriverError {
    fn from(irregular: IrregularInput) -> Self {
        Self::NotFile {
            shown: irregular.shown,
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<RunChildError> for MergeDriverError {
    fn from(error: RunChildError) -> Self {
        match error {
            RunChildError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Git(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WriteAtomicError> for MergeDriverError {
    fn from(error: WriteAtomicError) -> Self {
        match error {
            WriteAtomicError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Write(error),
        }
    }
}

/// What the wiring of the merge driver reads before it writes: the
/// repository that holds the wiki, and each attributes file the wiring
/// maps, with its name from the wiki's root and the blocks mapped there.
#[derive(Debug)]
pub struct Wiring {
    /// The top folder of the repository.
    repo: PathBuf,
    /// Each attributes file mapped.
    files: Vec<Mapped>,
}

/// An attributes file the wiring maps.
#[derive(Debug)]
struct Mapped {
    /// The file.
    path: PathBuf,
    /// The file as a refusal names it, from the wiki's root.
    shown: String,
    /// The blocks mapped in it.
    blocks: &'static [[&'static str; 2]],
}

/// Wires the merge driver for the repository that holds the wiki at `path`,
/// as v1's `configure_git_merge_driver` does, and returns a line for each
/// attributes file left as it stands, naming the file, the reason and the
/// mapping it lacks.
///
/// The driver is registered in the repository's local config. The indexes
/// are mapped in the attributes file at the repository's top, and the pages
/// in one in the wiki's root, so Markdown outside the wiki keeps git's own
/// merge; a wiki at the top holds both blocks in its one file. Only the
/// working tree is written: the user commits both files. Outside a
/// repository nothing is done, and where git names no place of the wiki in
/// it, nothing is mapped.
///
/// # Errors
///
/// Returns [`MergeDriverError::Config`] where git cannot set a key, and the
/// failure of a read or write of an attributes file.
pub fn configure(
    git: &Git,
    path: &Path,
    context: Context<'_>,
) -> Result<Vec<String>, MergeDriverError> {
    let wiring = read_wiring(git, path, context)?;
    write_wiring(git, wiring.as_ref(), context)
}

/// Reads what [`configure`] reads for the wiki at `path`, and writes
/// nothing: `init` and `config` read the wiring before their first write,
/// so an attributes file they cannot read leaves the tree as it was, and
/// [`write_wiring`] reads each file again, so an edit made in between is
/// kept. `path` may not exist yet: git answers from the nearest folder that
/// does, and a root below that folder is never the repository's top.
/// Returns `None` outside a repository.
///
/// # Errors
///
/// Returns the failure of git where it cannot be run, and of the read of an
/// attributes file.
pub fn read_wiring(
    git: &Git,
    path: &Path,
    context: Context<'_>,
) -> Result<Option<Wiring>, MergeDriverError> {
    // git answers for a root not made yet from the nearest folder that is.
    let mut start = path;
    while !fs::metadata(start).is_ok_and(|metadata| metadata.is_dir()) {
        start = start
            .parent()
            .expect("a wiki's root should lie below the root of the file system");
    }
    let Some(finished) = git
        .run(start, &["rev-parse", "--show-toplevel"], None, context)?
        .filter(|finished| finished.status.success())
    else {
        return Ok(None);
    };
    // A folder's name may end in white space, so only git's line break goes.
    let toplevel = finished
        .stdout
        .strip_suffix(b"\n")
        .unwrap_or(&finished.stdout);
    let repo = PathBuf::from(OsStr::from_bytes(toplevel));
    // git names the wiki's place in the repository, empty at the top, so no
    // comparison of paths misjudges a spelling folded or behind a link.
    let Some(finished) = git
        .run(start, &["rev-parse", "--show-prefix"], None, context)?
        .filter(|finished| finished.status.success())
    else {
        return Ok(Some(Wiring {
            repo,
            files: Vec::new(),
        }));
    };
    // A folder's name may be white space alone, so only git's line break goes.
    let prefix = finished
        .stdout
        .strip_suffix(b"\n")
        .unwrap_or(&finished.stdout);
    let files = if prefix.is_empty() && start == path {
        vec![Mapped {
            path: repo.join(ATTRIBUTES),
            shown: ATTRIBUTES.to_owned(),
            blocks: &[INDEX_ATTRIBUTES, PAGE_ATTRIBUTES],
        }]
    } else {
        // Each file is named from the wiki's root, as git's prefix places it.
        let depth = prefix
            .split(|&byte| byte == b'/')
            .filter(|part| !part.is_empty())
            .count()
            + path
                .strip_prefix(start)
                .map_or(0, |below| below.components().count());
        vec![
            Mapped {
                path: repo.join(ATTRIBUTES),
                shown: format!("{}{ATTRIBUTES}", "../".repeat(depth)),
                blocks: &[INDEX_ATTRIBUTES],
            },
            Mapped {
                path: path.join(ATTRIBUTES),
                shown: ATTRIBUTES.to_owned(),
                blocks: &[PAGE_ATTRIBUTES],
            },
        ]
    };
    // Each file is read here for its refusal alone: the write reads it again,
    // so an edit made while the command ran is appended to, never lost.
    for file in &files {
        read_attributes(&file.path, &file.shown)?;
    }
    Ok(Some(Wiring { repo, files }))
}

/// Writes the wiring [`read_wiring`] read, `None` outside a repository, as
/// [`configure`] does.
///
/// # Errors
///
/// Returns [`MergeDriverError::Config`] where git cannot set a key, and the
/// failure of a write of an attributes file.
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
        skipped.extend(append(git, &file.path, &file.shown, file.blocks, context)?);
    }
    Ok(skipped)
}

/// Refuses an attributes file git reads for the wiki at `path` that is a
/// FIFO, as v1's `GitInputs.refuse` judges them: git reads the
/// attributes file of the repository's top folder and of each folder down
/// to `path` for a file there, the repository's `info/attributes` and the
/// user's global file, and its read of a FIFO waits for a writer, so `git
/// check-attr` would hang, as would [`configure`], which reads the files of
/// the top folder and the wiki's root itself. `path` may not exist yet, as
/// at `init`. Outside a repository nothing is judged, and a file that cannot
/// be looked at is left to git.
///
/// # Errors
///
/// Returns [`MergeDriverError::NotFile`], which names the file relative to
/// `path`, or as git names it outside the worktree, the failure of git
/// where it cannot be run, and [`MergeDriverError::Interrupted`] where
/// `context` asks the run to stop.
pub fn refuse_irregular_attributes(
    git: &Git,
    path: &Path,
    context: Context<'_>,
) -> Result<(), MergeDriverError> {
    refuse_irregular(git, path, Input::Attributes, context)
}

/// Refuses an ignore file git reads for the wiki at `path` that is a FIFO,
/// as [`refuse_irregular_attributes`] refuses an attributes
/// file: [`configure`]'s read of whether an attributes file has changes
/// reads the ignore files of the repository's top folder and of each folder
/// down to the file's, the repository's `info/exclude` and the user's
/// global file.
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

/// Refuses a file of the kind `kind` git reads for the wiki at `path` that is
/// a FIFO.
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

/// Sets the key `key` of the local config of the repository at `repo` to
/// `value`, as v1 runs `git config` and fails where it fails.
fn set(
    git: &Git,
    repo: &Path,
    key: &str,
    value: &str,
    context: Context<'_>,
) -> Result<(), MergeDriverError> {
    let args = ["config", key, value];
    let finished = git.run(repo, &args, None, context)?;
    match finished {
        Some(finished) if finished.status.success() => Ok(()),
        finished => {
            let (code, stderr) = finished.map_or((-1, Vec::new()), |finished| {
                (
                    finished.status.code().unwrap_or(-1),
                    git::strip(&finished.stderr).to_vec(),
                )
            });
            Err(MergeDriverError::Config {
                args: args.map(str::to_owned).to_vec(),
                code,
                stderr,
            })
        }
    }
}

/// Appends to the attributes file `path`, named `shown` from the wiki's
/// root, each block of `blocks` whose mapping line it lacks, as v1's
/// `_append_attributes` does, and returns the warning if the file is skipped.
///
/// The bytes that stand are never rewritten, whatever their encoding: each
/// block follows the last line, set off by a blank line, in the file's own
/// line ending, CRLF once it holds a CRLF. A file with uncommitted changes,
/// one git does not track and one whose status is unknown are left as they
/// are, so the wiring never mixes with the user's pending work.
fn append(
    git: &Git,
    path: &Path,
    shown: &str,
    blocks: &[[&str; 2]],
    context: Context<'_>,
) -> Result<Option<String>, MergeDriverError> {
    let existing = read_attributes(path, shown)?;
    let data = existing.as_deref().unwrap_or_default();
    // A byte that is not UTF-8 reads as a character no line break holds, as
    // Python's `surrogateescape` reads it, so the lines are Python's.
    let current = String::from_utf8_lossy(data);
    let lines: Vec<&str> = text::splitlines(&current).collect();
    let missing: Vec<&[&str; 2]> = blocks
        .iter()
        .filter(|block| !lines.contains(&block[1]))
        .collect();
    if missing.is_empty() {
        return Ok(None);
    }
    // Read without the optional index lock a plain status takes, which would
    // fail a concurrent git add or commit in the same repository, and with
    // untracked files shown even where git ignores them.
    let folder = path.parent().unwrap_or(Path::new(""));
    let pathspec = format!("./{ATTRIBUTES}");
    let args = [
        "--no-optional-locks",
        "status",
        "--porcelain",
        "--untracked-files=all",
        "--ignored",
        "--",
        &pathspec,
    ];
    let status = git.read(folder, &args, context)?;
    // Status can miss a case alias or a path excluded from the checkout.
    // Require an empty index entry list for a new file, H for one git checks.
    let confirmed = if status.as_deref() == Some(b"") {
        let args = ["--no-optional-locks", "ls-files", "-v", "--", &pathspec];
        let expected: &[u8] = if existing.is_some() {
            b"H .gitattributes"
        } else {
            b""
        };
        git.read(folder, &args, context)?.as_deref() == Some(expected)
    } else {
        true
    };
    if status.as_deref() != Some(b"") || !confirmed {
        let mappings: Vec<String> = missing
            .iter()
            .map(|block| format!("'{}'", block[1]))
            .collect();
        let (reason, advice) = match status {
            None => ("git status failed", "."),
            Some(_) if !confirmed => ("git cannot confirm the file matches the index", "."),
            Some(status) if status.starts_with(b"!! ") => ("git ignores it", "."),
            Some(_) => (
                "it has uncommitted changes",
                "; commit the file, then run `wiki config`",
            ),
        };
        return Ok(Some(format!(
            "Skipping {}: {reason}, so wiki did not add {}{advice}",
            path::diagnostic(path),
            mappings.join(" and ")
        )));
    }
    let eol = if data.windows(2).any(|pair| pair == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut text = data.to_vec();
    for block in missing {
        // A block follows a blank line, and a last line that has no break
        // takes one first.
        if !text.is_empty() {
            if !text.ends_with(b"\n") {
                text.extend_from_slice(eol.as_bytes());
            }
            text.extend_from_slice(eol.as_bytes());
        }
        text.extend_from_slice(block.join(eol).as_bytes());
        text.extend_from_slice(eol.as_bytes());
    }
    let written = if existing.is_none() {
        filesystem::write_new(path, &text, context)?
    } else if read_attributes(path, shown)? == existing {
        filesystem::write_atomic(path, &text, context)?;
        true
    } else {
        false
    };
    if !written {
        return Ok(Some(format!(
            "Skipping {}: the file changed during setup.",
            path::diagnostic(path)
        )));
    }
    Ok(None)
}

/// Returns the bytes of the attributes file `path`, named `shown` from the
/// wiki's root, or `None` where it is missing.
///
/// Open without waiting for a FIFO writer (`O_NONBLOCK`) or following a
/// symlink (`O_NOFOLLOW`). A broken
/// symlink still occupies the name and must survive the run.
///
/// # Errors
///
/// Returns [`MergeDriverError::Link`] for a symlink and
/// [`MergeDriverError::NotFile`] for a file that is not regular, each
/// naming the file `shown`, and [`MergeDriverError::Read`] where it cannot
/// be opened or read.
fn read_attributes(path: &Path, shown: &str) -> Result<Option<Vec<u8>>, MergeDriverError> {
    let failed = |error| MergeDriverError::Read {
        path: path.to_path_buf(),
        error,
    };
    let not_file = || MergeDriverError::NotFile {
        shown: shown.to_owned(),
    };
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path);
    let mut file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        // A socket is never opened: its open fails, with `ENXIO` on Linux and
        // `EOPNOTSUPP` on macOS.
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENXIO | libc::EOPNOTSUPP)) => {
            return Err(not_file());
        }
        // `O_NOFOLLOW` fails a symlink with `ELOOP`, as a loop in the
        // folders above it fails.
        Err(error)
            if error.raw_os_error() == Some(libc::ELOOP)
                && fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink()) =>
        {
            return Err(MergeDriverError::Link {
                shown: shown.to_owned(),
            });
        }
        Err(error) => return Err(failed(error)),
    };
    if !file.metadata().map_err(failed)?.file_type().is_file() {
        return Err(not_file());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(failed)?;
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that an interrupt from git or from a write becomes the run's
    /// own, and that any other failure keeps its own variant.
    #[test]
    fn an_interrupt_from_any_step_is_the_runs_own() {
        let stopped = [
            MergeDriverError::from(RunChildError::Interrupted(Interrupted)),
            MergeDriverError::from(WriteAtomicError::Interrupted(Interrupted)),
        ];
        for error in stopped {
            assert!(
                matches!(error, MergeDriverError::Interrupted(_)),
                "{error:?}"
            );
        }
        let failed = RunChildError::Io(io::Error::other("no git"));
        assert!(matches!(
            MergeDriverError::from(failed),
            MergeDriverError::Git(_)
        ));
        let failed = WriteAtomicError::Write {
            error: io::Error::other("no room"),
        };
        assert!(matches!(
            MergeDriverError::from(failed),
            MergeDriverError::Write(_)
        ));
    }
}
