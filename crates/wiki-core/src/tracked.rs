//! Checks for Git-tracked symlinks on paths a command follows.
//!
//! A committed link can redirect a write outside a clone. Commands allow
//! local links only when every enclosing repository can rule out a tracked
//! link, including one indexed under a different spelling.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::hash_map::Entry;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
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
use crate::context::from_interruptible;
use crate::counts::CACHE;
use crate::filesystem::FileId;
use crate::filesystem::MAX_SYMLINKS;
use crate::git;
use crate::git::Git;
use crate::path_error::IoResultExt as _;
use crate::path_error::PathError;
use crate::retrieval_index;
use crate::retrieval_index::SNAPSHOTS_DIR;
use crate::search::DATABASE;
use crate::settings::WIKI_DIR;

/// SQLite can open the database, write-ahead log, shared memory and rollback
/// journal. The empty suffix names the database itself.
pub(crate) const INDEX_SUFFIXES: [&str; 4] = ["", "-wal", "-shm", "-journal"];

/// The paths [`refuse_linked_wiki`] checks below the root for each operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writes {
    /// The `.wiki` folder containing settings and staged Obsidian config.
    Settings,
    /// The settings folder and `.wiki/cache` for word counts.
    Cache,
    /// The cache and the search index's SQLite files.
    Index,
    /// The cache and the retrieval index's SQLite files for passage search and maps.
    Retrieval,
    /// The retrieval index and the directory for a new snapshot.
    PublishSnapshot,
    /// The cache and snapshot directory. A snapshot read skips the live index.
    Snapshot,
}

impl Writes {
    /// Lists paths in refusal order, including each file SQLite can follow.
    fn paths(self) -> Vec<PathBuf> {
        let mut paths = vec![PathBuf::from(WIKI_DIR)];
        let database = match self {
            Self::Settings => return paths,
            Self::Cache | Self::Snapshot => None,
            Self::Index => Some(DATABASE.to_owned()),
            Self::Retrieval | Self::PublishSnapshot => Some(retrieval_index::database_name(None)),
        };
        paths.push(PathBuf::from(CACHE));
        if let Some(database) = database {
            paths.extend(
                INDEX_SUFFIXES
                    .iter()
                    .map(|suffix| Path::new(CACHE).join(format!("{database}{suffix}"))),
            );
        }
        if matches!(self, Self::PublishSnapshot | Self::Snapshot) {
            paths.push(Path::new(CACHE).join(SNAPSHOTS_DIR));
        }
        paths
    }
}

/// A path contains a Git-tracked symlink or could not be checked.
#[derive(Debug, thiserror::Error)]
pub enum LinkedWikiError {
    /// A filesystem error prevented the check.
    #[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
    Io {
        /// The part of the path that failed.
        path: PathBuf,
        /// The error from the file system.
        error: io::Error,
    },
    /// A repository tracks a link on the route to the wiki.
    ///
    /// The repository can control both paths, so diagnostics quote each
    /// with Python's `repr` to escape line breaks and control characters.
    #[error(
        "Cannot write to the wiki: {} is a symlink git tracks.",
        path::py_repr(.path)
    )]
    TrackedPathLink {
        /// The absolute path of the link.
        path: PathBuf,
        /// The resolved target.
        target: PathBuf,
    },
    /// A repository tracks a link reached from a path below the root.
    #[error(
        "Cannot write to the wiki: {} is a symlink git tracks.",
        path::diagnostic(.path)
    )]
    TrackedLink {
        /// The link, relative to the root if it lies below it.
        path: PathBuf,
    },
    /// Git could not check a link on the route to the wiki.
    #[error(
        "Cannot write to the wiki: {} is a symlink, and git could not tell whether it is \
        tracked ({failure}).",
        path::py_repr(.path)
    )]
    UncheckedPathLink {
        /// The absolute path of the link.
        path: PathBuf,
        /// The first line of Git's diagnostic or the reason it could not run.
        failure: String,
    },
    /// Git could not check a link reached from a path below the root.
    #[error(
        "Cannot write to the wiki: {} is a symlink, and git could not tell whether it is \
        tracked ({failure}).",
        path::diagnostic(.path)
    )]
    UncheckedLink {
        /// The link, relative to the root if it lies below it.
        path: PathBuf,
        /// The first line of Git's diagnostic or the reason it could not run.
        failure: String,
    },
    /// Git cannot be run for a reason other than a missing file (see
    /// [`Git::run`]), or a pipe to it fails.
    #[error(transparent)]
    Git(RunChildError),
    /// The run was asked to stop while Git ran.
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

from_interruptible!(LinkedWikiError, RunChildError, Git);

/// Both a listing and a refusal apply to every link in the repository.
#[derive(Debug)]
enum IndexLinks {
    Listed(HashSet<FileId>),
    Unknown(String),
}

/// A per-run cache of tracked symlinks, queried lazily by repository.
#[derive(Debug)]
pub struct TrackedLinks<'a> {
    git: &'a Git,
    context: Context<'a>,
    listed: RefCell<HashMap<PathBuf, IndexLinks>>,
}

/// Whether an enclosing repository tracks a symlink.
pub(crate) enum Tracking {
    Untracked,
    Tracked,
    /// A missing or failed Git command prevents a definitive answer.
    Unknown(String),
}

impl<'a> TrackedLinks<'a> {
    /// Creates an empty cache for this run.
    #[must_use]
    pub fn new(git: &'a Git, context: Context<'a>) -> Self {
        Self {
            git,
            context,
            listed: RefCell::default(),
        }
    }

    /// Checks the link itself against each enclosing repository, innermost first.
    ///
    /// Git runs only in folders containing `.git`. A clone cannot commit that
    /// name, so a bare repository checked into a subdirectory cannot intercept
    /// discovery. Comparing identities catches a link indexed as `.OBSIDIAN`
    /// when a case-insensitive filesystem also finds it at `.obsidian`.
    ///
    /// # Errors
    ///
    /// Returns [`RunChildError`] for launch, pipe or interruption errors.
    /// A missing Git executable or failed index query yields [`Tracking::Unknown`].
    pub(crate) fn tracking(
        &self,
        path: &Path,
        link: &fs::Metadata,
    ) -> Result<Tracking, RunChildError> {
        let parent = path
            .parent()
            .expect("a checked path should lie in a folder");
        // Start discovery at the same physical directory as Git.
        let folder = path::realpath(parent, Path::new("/"))
            .expect("a path read from the file system should hold no NUL");
        let id = FileId::of(link);
        for repository in git::repository_folders(self.git, &folder) {
            let mut listed = self.listed.borrow_mut();
            let links = match listed.entry(repository) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let links = index_links(self.git, entry.key(), self.context)?;
                    entry.insert(links)
                }
            };
            match links {
                IndexLinks::Unknown(failure) => return Ok(Tracking::Unknown(failure.clone())),
                IndexLinks::Listed(links) if links.contains(&id) => return Ok(Tracking::Tracked),
                IndexLinks::Listed(_) => {}
            }
        }
        Ok(Tracking::Untracked)
    }

    /// Checks each link from `root` to `path`, including links inside targets
    /// and links traversed before `..`.
    pub(crate) fn check_path<E: From<PathError> + From<RunChildError>>(
        &self,
        root: &Path,
        path: &Path,
        check: impl Fn(&Path, Tracking) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut resolved = root.to_path_buf();
        let mut rest = path.to_path_buf();
        let mut followed = 0;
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
                    // A missing suffix can be created. A missing component
                    // before `..` would still break the original path.
                    Err(error)
                        if error.kind() == io::ErrorKind::NotFound
                            && !parts.any(|part| part == Component::ParentDir) =>
                    {
                        return Ok(());
                    }
                    Err(error) => return Err(error).with_path(&resolved).map_err(E::from),
                };
                if !metadata.is_symlink() {
                    continue;
                }
                check(&resolved, self.tracking(&resolved, &metadata)?)?;
                followed += 1;
                if followed > MAX_SYMLINKS {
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

/// Refuses tracked or unchecked symlinks before a write or snapshot read.
///
/// Checks each absolute route in `named` before the paths selected by `writes`
/// below `root`. An atomic replacement overwrites a symlink, so only its
/// containing folders need checking. SQLite follows links on individual files.
/// The retrieval store also refuses untracked links to database files.
///
/// # Errors
///
/// Returns [`LinkedWikiError::TrackedPathLink`] or
/// [`LinkedWikiError::UncheckedPathLink`] on the route to the wiki, and
/// [`LinkedWikiError::TrackedLink`] or [`LinkedWikiError::UncheckedLink`] on
/// a path below the root. Returns [`LinkedWikiError::Io`] for a filesystem
/// error, [`LinkedWikiError::Git`] for a launch or pipe failure, and
/// [`LinkedWikiError::Interrupted`] if the run is asked to stop.
pub fn refuse_linked_wiki(
    links: &TrackedLinks<'_>,
    named: &[PathBuf],
    root: &Path,
    writes: Writes,
) -> Result<(), LinkedWikiError> {
    for path in named {
        links.check_path(Path::new("/"), path, refuse_path_link)?;
    }
    for relative in writes.paths() {
        links.check_path(root, &relative, |path, tracking| {
            let path = path.strip_prefix(root).unwrap_or(path).to_path_buf();
            match tracking {
                Tracking::Untracked => Ok(()),
                Tracking::Tracked => Err(LinkedWikiError::TrackedLink { path }),
                Tracking::Unknown(failure) => Err(LinkedWikiError::UncheckedLink { path, failure }),
            }
        })?;
    }
    Ok(())
}

/// The diagnostic for a link on the route to the wiki also shows its target
/// so the user can reach the same wiki by its real path.
fn refuse_path_link(path: &Path, tracking: Tracking) -> Result<(), LinkedWikiError> {
    let path = path.to_path_buf();
    match tracking {
        Tracking::Untracked => Ok(()),
        Tracking::Tracked => {
            let target = path::realpath(&path, Path::new("/"))
                .expect("a path read from the file system should hold no NUL");
            Err(LinkedWikiError::TrackedPathLink { path, target })
        }
        Tracking::Unknown(failure) => Err(LinkedWikiError::UncheckedPathLink { path, failure }),
    }
}

/// Lists the indexed symlinks still present in this checkout.
///
/// Two submodules can share a Git directory on a case-insensitive volume.
/// Its index may describe the other checkout, so first verify that Git names
/// this folder as its working tree. A `.git` file can also point to a bare
/// repository with no working tree.
fn index_links(
    git: &Git,
    folder: &Path,
    context: Context<'_>,
) -> Result<IndexLinks, RunChildError> {
    let top = git.run(folder, &["rev-parse", "--show-toplevel"], None, context)?;
    if let Some(top) = top.as_ref().filter(|finished| finished.status.success()) {
        if !same_work_tree(folder, &top.stdout) {
            return Ok(IndexLinks::Unknown(
                "git names a different working tree".to_owned(),
            ));
        }
    } else {
        let bare = git.read(folder, &["rev-parse", "--is-bare-repository"], context)?;
        if bare.as_deref() != Some(b"true") {
            return Ok(IndexLinks::Unknown(git_failure(top.as_ref())));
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
        return Ok(IndexLinks::Unknown(git_failure(listed.as_ref())));
    };
    let links = listed
        .stdout
        .split(|&byte| byte == 0)
        .filter_map(|entry| indexed_link(folder, entry))
        .collect();
    Ok(IndexLinks::Listed(links))
}

fn same_work_tree(folder: &Path, reported: &[u8]) -> bool {
    // Strip only Git's line break. A folder name can end in whitespace.
    let path = reported.strip_suffix(b"\n").unwrap_or(reported);
    let here = fs::metadata(folder);
    let there = fs::metadata(OsStr::from_bytes(path));
    matches!((here, there), (Ok(here), Ok(there)) if FileId::of(&here) == FileId::of(&there))
}

/// Reads a `git ls-files --stage -z` record. Mode 120000 denotes a symlink.
/// Only the first tab separates the header from the raw path.
fn indexed_link(folder: &Path, entry: &[u8]) -> Option<FileId> {
    let entry = entry.strip_prefix(b"120000 ")?;
    let path = entry.splitn(2, |&byte| byte == b'\t').nth(1)?;
    let metadata = fs::symlink_metadata(folder.join(OsStr::from_bytes(path))).ok()?;
    metadata.is_symlink().then(|| FileId::of(&metadata))
}

/// Returns one diagnostic line even when Git prints a path with invalid UTF-8.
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
