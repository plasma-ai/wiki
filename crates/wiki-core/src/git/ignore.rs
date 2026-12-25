//! The repository's ignore rules as a wiki exclusion source.
//!
//! `--no-index` applies the patterns even to tracked files. Disabling the
//! user's excludes file keeps the wiki contents consistent across clones.

use std::collections::HashSet;
use std::path::Path;

use crate::context::Context;
use crate::git;
use crate::git::Git;
use crate::git::Input;
use crate::git::InputError;
use crate::walk;
use crate::walk::INDEX;

const CHECK_IGNORE: [&str; 7] = [
    "--no-optional-locks",
    "-c",
    "core.excludesFile=/dev/null",
    "check-ignore",
    "-z",
    "--stdin",
    "--no-index",
];

/// The result of asking Git which paths the repository ignores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoreProbe {
    /// The matching candidates, each in its original spelling.
    Matched(HashSet<Vec<u8>>),
    /// No repository encloses the root, so no fence applies.
    NoRepository,
    /// A repository exists but Git failed or is missing. The caller reports
    /// `git_fence_unavailable` because indexing may adopt ignored files.
    Unavailable,
}

impl IgnoreProbe {
    /// Returns whether the repository ignores the entire wiki.
    ///
    /// Both the root and its index must match. At the repository root a
    /// `*` pattern matches `.` even if later patterns take files back.
    pub fn ignores_wiki(&self) -> bool {
        match self {
            Self::Matched(matched) => {
                matched.contains(b".".as_slice()) && matched.contains(INDEX.as_bytes())
            }
            Self::NoRepository | Self::Unavailable => false,
        }
    }

    /// Returns whether the fence excludes `candidate`.
    ///
    /// An ignored wiki still indexes its own contents.
    pub fn fences(&self, candidate: &[u8]) -> bool {
        match self {
            Self::Matched(matched) => !self.ignores_wiki() && matched.contains(candidate),
            Self::NoRepository | Self::Unavailable => false,
        }
    }

    /// Returns the ignored paths below the root, or an empty set if the
    /// whole wiki is ignored or Git gave no answer.
    pub fn into_fence(self) -> HashSet<Vec<u8>> {
        if self.ignores_wiki() {
            return HashSet::new();
        }
        match self {
            Self::Matched(mut matched) => {
                matched.remove(b".".as_slice());
                matched
            }
            Self::NoRepository | Self::Unavailable => HashSet::new(),
        }
    }
}

/// The result of probing one folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderFence {
    /// Whether the folder is fenced.
    pub fenced: bool,
    /// Whether the caller should report `git_fence_unavailable`.
    pub unavailable: bool,
}

/// Checks raw paths relative to `root` in one `git check-ignore` call.
///
/// Git exits 0 for matches and 1 for no matches. Other statuses leave the
/// fence unavailable inside a repository.
///
/// # Errors
///
/// Returns [`InputError::NotFile`] if an ignore file is a FIFO, and
/// [`InputError::Git`] for startup or I/O errors and interrupts from [`Git::run`].
pub fn check_ignore<C: AsRef<[u8]>>(
    git: &Git,
    root: &Path,
    candidates: impl IntoIterator<Item = C>,
    context: Context<'_>,
) -> Result<IgnoreProbe, InputError> {
    let mut payload = Vec::new();
    for candidate in candidates {
        push_candidate(&mut payload, b"", candidate.as_ref());
    }
    gitignore_matches(git, root, payload, context)
}

/// Checks whether the repository fences a possibly missing folder below `root`.
///
/// Git cannot match a directory-only pattern like `scratch/` against a
/// missing folder's bare name. Probing its index forces Git to treat the
/// parent as a directory and catches an uncommittable index too.
///
/// # Errors
///
/// Returns the errors of [`check_ignore`].
pub fn probe_gitignore_fence(
    git: &Git,
    root: &Path,
    relative: &[u8],
    context: Context<'_>,
) -> Result<FolderFence, InputError> {
    let index = [relative, b"/", INDEX.as_bytes()].concat();
    let probed: [&[u8]; 3] = [b".", INDEX.as_bytes(), &index];
    let probe = check_ignore(git, root, probed, context)?;
    Ok(FolderFence {
        fenced: probe.fences(&index),
        unavailable: probe == IgnoreProbe::Unavailable,
    })
}

/// Appends a NUL-terminated path without allocating a string per entry.
/// The `./` prefix keeps Git from reading a leading colon as pathspec magic.
pub(crate) fn push_candidate(payload: &mut Vec<u8>, folder: &[u8], name: &[u8]) {
    payload.extend_from_slice(b"./");
    if !folder.is_empty() {
        payload.extend_from_slice(folder);
        payload.push(b'/');
    }
    payload.extend_from_slice(name);
    payload.push(0);
}

/// Lists the folders whose ignore files Git reads for the candidates.
pub(crate) fn candidate_folders(payload: &[u8]) -> Vec<Vec<u8>> {
    git::enclosing_folders(candidates(payload).map(walk::parent))
}

/// Git echoes paths in the framing used by [`push_candidate`].
fn candidates(payload: &[u8]) -> impl Iterator<Item = &[u8]> {
    payload
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.strip_prefix(b"./").unwrap_or(entry))
}

/// Checks the paths assembled by [`push_candidate`].
pub(crate) fn gitignore_matches(
    git: &Git,
    root: &Path,
    payload: Vec<u8>,
    context: Context<'_>,
) -> Result<IgnoreProbe, InputError> {
    let inputs = git.inputs(root, false, context)?;
    // Outside a repository, check-ignore would exit without reading the
    // paths. Keep probing a visible repository even if rev-parse failed.
    if !inputs.is_in_worktree() && !git::in_repository(git, root) {
        return Ok(IgnoreProbe::NoRepository);
    }
    let folders = candidate_folders(&payload);
    inputs.refuse(Input::Ignores, &folders, false)?;
    let finished = git.run(root, &CHECK_IGNORE, Some(payload), context)?;
    let Some(finished) = finished.filter(|finished| matches!(finished.status.code(), Some(0 | 1)))
    else {
        return Ok(if git::in_repository(git, root) {
            IgnoreProbe::Unavailable
        } else {
            IgnoreProbe::NoRepository
        });
    };
    let matched = candidates(&finished.stdout).map(<[u8]>::to_vec).collect();
    Ok(IgnoreProbe::Matched(matched))
}
