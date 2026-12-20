//! The symlinks git tracks, which a run refuses where it would write or read
//! through one, as v1's `_link_tracking` and the functions it calls judge
//! them: a clone's committed link would lead the run out of the repository.
//! A link git does not track is the user's own, and a run follows it. A
//! command that writes in the wiki checks the links on its way there first
//! ([`refuse_linked_wiki`]), and the Obsidian install checks those it writes
//! through or reads.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::codec;
use wiki_pytext::path;
use wiki_pytext::unicode;

use crate::child::Finished;
use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::counts::CACHE;
use crate::git;
use crate::git::Git;
use crate::path_error::IoResultExt as _;
use crate::path_error::PathError;
use crate::search::DATABASE;
use crate::settings::WIKI_DIR;

/// The suffixes of the search index's files that SQLite writes through a
/// link: the index's own, its write-ahead log's two, and the rollback
/// journal's, which it opens as it sets the index up.
const INDEX_SUFFIXES: [&str; 4] = ["", "-wal", "-shm", "-journal"];

/// What a command writes below the wiki's root, which says the paths there
/// that [`refuse_linked_wiki`] checks, as the `writes` of v1's
/// `Wiki._check_links` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writes {
    /// The settings file and the staged Obsidian config, in `.wiki`, as
    /// `config` writes them.
    Settings,
    /// Those and the counts cache, in `.wiki/cache`, as `init`, `update`,
    /// `new` and `map` write it.
    Cache,
    /// `.wiki` and the search index's files in `.wiki/cache`, which SQLite
    /// writes through a link, as `search` writes them.
    Index,
}

/// A path a command writes in the wiki through is a symlink git tracks or
/// cannot tell of ([`refuse_linked_wiki`]).
#[derive(Debug, thiserror::Error)]
pub enum LinkedWikiError {
    /// A path cannot be followed far enough to check its links.
    #[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
    Io {
        /// The part of the path that failed.
        path: PathBuf,
        /// The error from the file system.
        error: io::Error,
    },
    /// A part of a path the command names the wiki by is a symlink git
    /// tracks: a clone's committed link would have the command write where
    /// it leads, outside the repository. A repository above the wiki, such
    /// as a home folder kept as one, may track a link the user made, which
    /// the wiki's real path passes by. A clone may choose the path's names
    /// and the link's text, so each shows as Python's `repr` shows it, a
    /// line end or an escape sequence in it as text.
    #[error(
        "Cannot write to the wiki: {} is a symlink git tracks.",
        path::py_repr(.path)
    )]
    TrackedPathLink {
        /// The link, whole.
        path: PathBuf,
        /// Where the link leads, resolved.
        target: PathBuf,
    },
    /// A path below the root the command writes in or through is a symlink
    /// git tracks, as [`LinkedWikiError::TrackedPathLink`] is.
    #[error(
        "Cannot write to the wiki: {} is a symlink git tracks.",
        path::diagnostic(.path)
    )]
    TrackedLink {
        /// The link, relative to the root if it lies below it.
        path: PathBuf,
    },
    /// A part of a path the command names the wiki by is a symlink below a
    /// `.git` where git is missing or fails, so git cannot tell whether it
    /// tracks the link. The path shows as
    /// [`LinkedWikiError::TrackedPathLink`]'s does.
    #[error(
        "Cannot write to the wiki: {} is a symlink, and git could not tell whether it is \
        tracked ({failure}).",
        path::py_repr(.path)
    )]
    UncheckedPathLink {
        /// The link, whole.
        path: PathBuf,
        /// The line git failed with, or what stopped it.
        failure: String,
    },
    /// A path below the root the command writes in or through is a symlink
    /// git cannot tell of, as [`LinkedWikiError::UncheckedPathLink`] is.
    #[error(
        "Cannot write to the wiki: {} is a symlink, and git could not tell whether it is \
        tracked ({failure}).",
        path::diagnostic(.path)
    )]
    UncheckedLink {
        /// The link, relative to the root if it lies below it.
        path: PathBuf,
        /// The line git failed with, or what stopped it.
        failure: String,
    },
    /// git cannot be run for a reason other than a missing file (see
    /// [`Git::run`]), or a pipe to it fails.
    #[error(transparent)]
    Git(RunChildError),
    /// The run was asked to stop while git ran.
    #[error(transparent)]
    Interrupted(Interrupted),
}

impl From<PathError> for LinkedWikiError {
    fn from(error: PathError) -> Self {
        Self::Io {
            path: error.path,
            error: error.source,
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<RunChildError> for LinkedWikiError {
    fn from(error: RunChildError) -> Self {
        match error {
            RunChildError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Git(error),
        }
    }
}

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

    /// Check each link on the way from the resolved folder `root` to `path`,
    /// including links in a target and links traversed before a `..`.
    /// A missing suffix can be created. A missing component before `..`
    /// would leave the original path broken even after the write.
    pub(crate) fn check_path<E: From<PathError> + From<RunChildError>>(
        &self,
        root: &Path,
        path: &Path,
        check: impl Fn(&Path, Tracking) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut resolved = root.to_path_buf();
        let mut rest = path.to_path_buf();
        let mut links = 0;
        'walk: loop {
            let mut parts = rest.components();
            while let Some(part) = parts.next() {
                if part == Component::ParentDir {
                    fs::metadata(resolved.join("..")).with_path(&resolved)?;
                    resolved.pop();
                    continue;
                }
                resolved.push(part);
                let metadata = match fs::symlink_metadata(&resolved) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        if error.kind() == io::ErrorKind::NotFound
                            && !parts.any(|part| part == Component::ParentDir)
                        {
                            return Ok(());
                        }
                        return Err(error).with_path(&resolved).map_err(E::from);
                    }
                };
                if !metadata.is_symlink() {
                    continue;
                }
                check(&resolved, self.tracking(&resolved, &metadata)?)?;
                // Linux follows at most 40 links per lookup, including a loop.
                links += 1;
                if links > 40 {
                    return Err(io::Error::from_raw_os_error(libc::ELOOP))
                        .with_path(&resolved)
                        .map_err(E::from);
                }
                let target = fs::read_link(&resolved).with_path(&resolved)?;
                resolved.pop();
                rest = target.join(parts.as_path());
                continue 'walk;
            }
            return Ok(());
        }
    }
}

/// Refuses, before a command's first write, a symlink git tracks, or one
/// git cannot tell of, that the command would write in the wiki at `root`
/// through, as v1's `Wiki._check_links` does: a clone's committed link at
/// the wiki's folder, at `.wiki` or at `.wiki/cache` would have it write
/// pages, indexes, settings or caches wherever the link leads, outside the
/// repository. Each part of each path in `named`, the paths the command
/// names the wiki by, absolute, is checked where it is a symlink, and so is
/// each path below the root the command writes in or through, as `writes`
/// says. A file the command writes whole, such as the settings file,
/// replaces a link and is not checked. A link git does not track is the
/// user's own, and the command follows it.
///
/// # Errors
///
/// Returns [`LinkedWikiError::TrackedPathLink`] and
/// [`LinkedWikiError::TrackedLink`] for a symlink git tracks,
/// [`LinkedWikiError::UncheckedPathLink`] and
/// [`LinkedWikiError::UncheckedLink`] for one git cannot tell of,
/// [`LinkedWikiError::Io`] where a path cannot be checked,
/// [`LinkedWikiError::Git`] where git cannot be run, and
/// [`LinkedWikiError::Interrupted`] where the run is asked to stop.
pub fn refuse_linked_wiki(
    links: &TrackedLinks<'_>,
    named: &[PathBuf],
    root: &Path,
    writes: Writes,
) -> Result<(), LinkedWikiError> {
    // Each symlink on a path the command names the wiki by, from the top.
    for path in named {
        links.check_path(Path::new("/"), path, |path, tracking| {
            refuse_link(path, tracking, Place::OnPath)
        })?;
    }
    // The paths below the root the command writes in or through.
    let mut written = vec![PathBuf::from(WIKI_DIR)];
    if writes != Writes::Settings {
        written.push(PathBuf::from(CACHE));
    }
    if writes == Writes::Index {
        written.extend(
            INDEX_SUFFIXES
                .iter()
                .map(|suffix| Path::new(CACHE).join(format!("{DATABASE}{suffix}"))),
        );
    }
    for relative in &written {
        links.check_path(root, relative, |path, tracking| {
            let shown = path.strip_prefix(root).unwrap_or(path);
            refuse_link(shown, tracking, Place::BelowRoot)
        })?;
    }
    Ok(())
}

/// Where a link [`refuse_linked_wiki`] checks stands, which says the
/// refusal that names it.
#[derive(Clone, Copy)]
enum Place {
    /// A part of a path the command names the wiki by.
    OnPath,
    /// A path below the root the command writes in or through.
    BelowRoot,
}

/// Refuses `path`, a link standing at `place`, where it is a symlink git
/// tracks, or one in a repository where git cannot tell
/// ([`TrackedLinks::tracking`]).
fn refuse_link(path: &Path, tracking: Tracking, place: Place) -> Result<(), LinkedWikiError> {
    let shown = path.to_path_buf();
    match (tracking, place) {
        (Tracking::Untracked, _) => Ok(()),
        (Tracking::Tracked, Place::OnPath) => {
            let target = path::realpath(path, Path::new("/"))
                .expect("a path read from the file system should hold no NUL");
            Err(LinkedWikiError::TrackedPathLink {
                path: shown,
                target,
            })
        }
        (Tracking::Tracked, Place::BelowRoot) => Err(LinkedWikiError::TrackedLink { path: shown }),
        (Tracking::Unknown(failure), Place::OnPath) => Err(LinkedWikiError::UncheckedPathLink {
            path: shown,
            failure,
        }),
        (Tracking::Unknown(failure), Place::BelowRoot) => Err(LinkedWikiError::UncheckedLink {
            path: shown,
            failure,
        }),
    }
}

/// Returns each symlink an index holds below `folder`, which holds a `.git`,
/// by the device and inode of the link, as v1's `_index_links` does.
///
/// Two submodules can share a git directory on a volume that folds case.
/// Its index can then describe the other checkout and miss a committed
/// link in `folder`. Trust the index only where git names `folder` as
/// its working tree. A `.git` file can also name a bare repository,
/// which has no working tree and usually no index. An entry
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
    let top = git.run(folder, &["rev-parse", "--show-toplevel"], None, context)?;
    if let Some(top) = top.as_ref().filter(|finished| finished.status.success()) {
        // Only git's line break goes: the folder's name may end in white space.
        let path = top.stdout.strip_suffix(b"\n").unwrap_or(&top.stdout);
        let here = fs::metadata(folder);
        let there = fs::metadata(OsStr::from_bytes(path));
        if !matches!(
            (here, there),
            (Ok(here), Ok(there)) if (here.dev(), here.ino()) == (there.dev(), there.ino())
        ) {
            return Ok(Err("git names a different working tree".to_owned()));
        }
    } else {
        let bare = git.read(folder, &["rev-parse", "--is-bare-repository"], context)?;
        if bare.as_deref() != Some(b"true") {
            return Ok(Err(git_failure(top.as_ref())));
        }
    }
    // List from folder even for a bare repository, which has no working tree.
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
    // A byte that does not decode is neither white space nor a line
    // break. Keep it for the diagnostic instead of replacing it.
    let stderr = git::strip(&finished.stderr);
    if stderr.is_empty() {
        return format!("git ended with {}", finished.status);
    }
    let mut end = 0;
    for chunk in stderr.utf8_chunks() {
        if let Some(at) = chunk.valid().find(|c| unicode::LINE_BREAK.contains(c)) {
            end += at;
            break;
        }
        end += chunk.valid().len() + chunk.invalid().len();
    }
    path::diagnostic(OsStr::from_bytes(git::strip(&stderr[..end]))).into_owned()
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    /// Checks that an interrupt from git becomes the check's own, and that
    /// any other failure of the run of git keeps its own variant.
    #[test]
    fn an_interrupt_from_git_is_the_checks_own() {
        assert!(matches!(
            LinkedWikiError::from(RunChildError::Interrupted(Interrupted)),
            LinkedWikiError::Interrupted(_)
        ));
        let broken = RunChildError::Io(io::Error::other("broken pipe"));
        assert!(matches!(
            LinkedWikiError::from(broken),
            LinkedWikiError::Git(_)
        ));
    }
}
