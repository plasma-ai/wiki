//! The symlinks git tracks, which a run refuses where it would write or read
//! through one, as v1's `_link_tracking` and the functions it calls judge
//! them: a clone's committed link would lead the run out of the repository.
//! A link git does not track is the user's own, and a run follows it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::path;
use wiki_pytext::text;

use crate::child::Finished;
use crate::child::RunChildError;
use crate::context::Context;
use crate::git;
use crate::git::Git;

/// The symlinks a repository's index holds below a folder that holds a
/// `.git`, each by the device and inode of the link, or the line git failed
/// with ([`index_links`]).
type IndexLinks = Result<HashSet<(u64, u64)>, String>;

/// The symlinks git tracks, listed for each folder holding a `.git` above a
/// link a check meets and kept for the run.
#[derive(Debug)]
pub struct TrackedLinks<'a> {
    /// The run's git.
    git: &'a Git,
    /// The run's context.
    context: Context<'a>,
    /// The links each folder's index holds, by the folder.
    listed: RefCell<HashMap<PathBuf, IndexLinks>>,
}

/// Whether git tracks a symlink.
pub(crate) enum Tracking {
    /// No index of a folder holding a `.git` above the link holds it.
    Untracked,
    /// The index of a folder holding a `.git` above the link holds it.
    Tracked,
    /// git is missing or fails in a folder holding a `.git` above the link:
    /// the line it failed with.
    Unknown(String),
}

impl<'a> TrackedLinks<'a> {
    /// Creates the listings of a run with `git` and `context`, none listed
    /// yet.
    #[must_use]
    pub fn new(git: &'a Git, context: Context<'a>) -> Self {
        Self {
            git,
            context,
            listed: RefCell::default(),
        }
    }

    /// Returns whether git tracks the symlink `path`, whose own metadata is
    /// `link`, as v1's `_link_tracking` does. git runs only in a folder that
    /// holds a `.git`, each such folder from the link's folder up, the
    /// innermost first ([`git::repository_folders`]): the wiki's own
    /// repository, a submodule, a repository cloned inside the wiki, and the
    /// repository around a submodule. A clone can commit no `.git`, so git
    /// there finds that one first and never a bare repository a clone
    /// commits, whatever git's version. Every symlink an index holds below
    /// the folder is compared with the link by device and inode
    /// ([`index_links`]), so a link committed under a name that a volume that
    /// folds case finds at `path`, such as `.OBSIDIAN` or `Wiki/.obsidian`
    /// for `wiki/.obsidian`, is the same link. Where git is missing or fails
    /// in such a folder, as in a repository it refuses for its owner or below
    /// a `.git` that holds no repository, git cannot tell.
    ///
    /// # Errors
    ///
    /// Returns [`RunChildError`] where git cannot be started for a reason
    /// other than a missing file (see [`Git::run`]), where a pipe fails, or
    /// where the run is asked to stop.
    pub(crate) fn tracking(
        &self,
        path: &Path,
        link: &fs::Metadata,
    ) -> Result<Tracking, RunChildError> {
        let parent = path
            .parent()
            .expect("a checked path should lie in a folder");
        // git finds a repository from the folder's real path, so the walk
        // starts there too.
        let folder = path::realpath(parent, Path::new("/"))
            .expect("a path read from the file system should hold no NUL");
        for holder in git::repository_folders(self.git, &folder) {
            let mut listed = self.listed.borrow_mut();
            let links = match listed.get(&holder) {
                Some(links) => links,
                None => {
                    let links = index_links(self.git, &holder, self.context)?;
                    listed.entry(holder).or_insert(links)
                }
            };
            match links {
                Err(failure) => return Ok(Tracking::Unknown(failure.clone())),
                Ok(links) if links.contains(&(link.dev(), link.ino())) => {
                    return Ok(Tracking::Tracked);
                }
                Ok(_) => {}
            }
        }
        Ok(Tracking::Untracked)
    }
}

/// Returns each symlink an index holds below `folder`, which holds a `.git`,
/// by the device and inode of the link, as v1's `_index_links` does: git runs
/// in `folder` with `folder` as its working tree whatever the repository's
/// own settings name, as another submodule's settings can point the module
/// folder of a submodule at another path while its index still holds the
/// submodule's links. git still finds the repository from `folder`, so its
/// check of the repository's owner holds. A bare repository a `.git` file
/// names lists only what an index of its own holds, mostly nothing. An entry
/// git lists with a symlink's mode counts where the working tree holds a link
/// at its path, which git names from `folder`. Where git is missing or fails,
/// the answer is the line it failed with ([`git_failure`]).
///
/// # Errors
///
/// Returns [`RunChildError`] where git cannot be started for a reason other
/// than a missing file (see [`Git::run`]), where a pipe fails, or where
/// `context` asks the run to stop.
fn index_links(
    git: &Git,
    folder: &Path,
    context: Context<'_>,
) -> Result<IndexLinks, RunChildError> {
    let mut work_tree = OsString::from("--work-tree=");
    work_tree.push(folder);
    let args = [
        OsStr::new("--no-optional-locks"),
        &work_tree,
        OsStr::new("ls-files"),
        OsStr::new("-z"),
        OsStr::new("--stage"),
    ];
    let listed = git.run(folder, &args, None, context)?;
    let Some(listed) = listed.as_ref().filter(|finished| finished.status.success()) else {
        return Ok(Err(git_failure(listed.as_ref())));
    };
    let mut links = HashSet::new();
    // Each entry is `<mode> <object> <stage>\t<path>`, and a symlink's mode
    // is 120000.
    for entry in listed.stdout.split(|&byte| byte == 0) {
        let Some(tab) = entry.iter().position(|&byte| byte == b'\t') else {
            continue;
        };
        if !entry.starts_with(b"120000 ") {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(folder.join(OsStr::from_bytes(&entry[tab + 1..])))
        else {
            continue;
        };
        if metadata.is_symlink() {
            links.insert((metadata.dev(), metadata.ino()));
        }
    }
    Ok(Ok(links))
}

/// Returns the line git failed with, or what stopped it, for a refusal to
/// show, as v1's `_git_failure` does: `finished` is `None` where git is
/// missing.
fn git_failure(finished: Option<&Finished>) -> String {
    let Some(finished) = finished else {
        return "git was not found".to_owned();
    };
    let stderr = String::from_utf8_lossy(&finished.stderr);
    text::splitlines(&stderr)
        .map(text::strip)
        .find(|line| !line.is_empty())
        .map_or_else(
            || format!("git ended with {}", finished.status),
            ToOwned::to_owned,
        )
}
