//! The wiring of git's `wiki` merge driver for the repository that holds a
//! wiki, v1's `configure_git_merge_driver`: the driver registered in the
//! repository's local config, and the `.gitattributes` lines that map files
//! to it. Other projects match these bytes, so each is v1's.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::codec;
use wiki_pytext::path;
use wiki_pytext::repr;
use wiki_pytext::text;

use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::filesystem;
use crate::filesystem::WriteAtomicError;
use crate::git::Git;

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
    #[error("git {} failed (exit {code}): {}", .args.join(" "), repr::py_repr(.stderr))]
    Config {
        /// The arguments of the failed call.
        args: Vec<String>,
        /// The status it exited with.
        code: i32,
        /// What it wrote on stderr, without the white space at either end.
        stderr: String,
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
    /// An attributes file cannot be written.
    #[error(transparent)]
    Write(WriteAtomicError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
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

/// Wires the merge driver for the repository that holds the wiki at `path`,
/// as v1's `configure_git_merge_driver` does, and returns a line for each
/// attributes file left as it stands for its uncommitted changes, which
/// names the file and the mapping it lacks.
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
    let Some(toplevel) = git.read(path, &["rev-parse", "--show-toplevel"], context)? else {
        return Ok(Vec::new());
    };
    let repo = PathBuf::from(OsStr::from_bytes(&toplevel));
    set(git, &repo, "merge.wiki.name", DRIVER_NAME, context)?;
    set(git, &repo, "merge.wiki.driver", DRIVER, context)?;
    // git names the wiki's place in the repository, empty at the top, so no
    // comparison of paths misjudges a spelling folded or behind a link.
    let Some(prefix) = git.read(path, &["rev-parse", "--show-prefix"], context)? else {
        return Ok(Vec::new());
    };
    let skipped = if prefix.is_empty() {
        vec![append(
            git,
            &repo.join(ATTRIBUTES),
            &[INDEX_ATTRIBUTES, PAGE_ATTRIBUTES],
            context,
        )?]
    } else {
        vec![
            append(git, &repo.join(ATTRIBUTES), &[INDEX_ATTRIBUTES], context)?,
            append(git, &path.join(ATTRIBUTES), &[PAGE_ATTRIBUTES], context)?,
        ]
    };
    Ok(skipped.into_iter().flatten().collect())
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
            let (code, stderr) = finished.map_or((-1, String::new()), |finished| {
                let stderr = String::from_utf8_lossy(&finished.stderr);
                (
                    finished.status.code().unwrap_or(-1),
                    text::strip(&stderr).to_owned(),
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

/// Appends to the attributes file `path` each block of `blocks` whose
/// mapping line it lacks, as v1's `_append_attributes` does, and returns the
/// line that says the file was left as it stands, where it has uncommitted
/// changes.
///
/// The bytes that stand are never rewritten, whatever their encoding: each
/// block follows the last line, set off by a blank line, in the file's own
/// line ending, CRLF once it holds a CRLF. A file with uncommitted changes,
/// or one git does not track, is left as it is, so the wiring never mixes
/// with the user's pending work; the next run on a clean file writes it.
fn append(
    git: &Git,
    path: &Path,
    blocks: &[[&str; 2]],
    context: Context<'_>,
) -> Result<Option<String>, MergeDriverError> {
    let data = if fs::metadata(path).is_ok() {
        fs::read(path).map_err(|error| MergeDriverError::Read {
            path: path.to_path_buf(),
            error,
        })?
    } else {
        Vec::new()
    };
    // A byte that is not UTF-8 reads as a character no line break holds, as
    // Python's `surrogateescape` reads it, so the lines are Python's.
    let current = String::from_utf8_lossy(&data);
    let lines: Vec<&str> = text::splitlines(&current).collect();
    let missing: Vec<&[&str; 2]> = blocks
        .iter()
        .filter(|block| !lines.contains(&block[1]))
        .collect();
    if missing.is_empty() {
        return Ok(None);
    }
    // Read without the optional index lock a plain status takes, which would
    // fail a concurrent git add or commit in the same repository.
    let folder = path.parent().unwrap_or(Path::new(""));
    let mut pathspec = b"./".to_vec();
    pathspec.extend_from_slice(path.file_name().unwrap_or_default().as_bytes());
    let args = [
        OsStr::new("--no-optional-locks"),
        OsStr::new("status"),
        OsStr::new("--porcelain"),
        OsStr::new("--"),
        OsStr::from_bytes(&pathspec),
    ];
    if git
        .read(folder, &args, context)?
        .is_some_and(|status| !status.is_empty())
    {
        let mappings: Vec<String> = missing
            .iter()
            .map(|block| format!("'{}'", block[1]))
            .collect();
        return Ok(Some(format!(
            "Skipping {}: it has uncommitted changes, so wiki did not add {}; commit the \
            file, then run `wiki config`",
            path::py_display(path),
            mappings.join(" and ")
        )));
    }
    let eol = if data.windows(2).any(|pair| pair == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut text = data;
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
    filesystem::write_atomic(path, &text, context)?;
    Ok(None)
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
