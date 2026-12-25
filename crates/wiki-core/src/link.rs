//! Link targets, suggested corrections and `links.external` folders.
//!
//! Containment uses normalized path components as written. Filesystem probes
//! follow symlinks, except when checking why the walk skipped an entry.
//!
//! A wiki enclosing an external target is a guest. It supplies its own
//! exclusion patterns and Git ignore rules. Checking a link never runs a
//! guest's hook or reports its settings warnings.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::ffi::OsStringExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;

use wiki_pytext::path;
use wiki_pytext::repr;

use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::git::Git;
use crate::link::guest::GuestCache;
use crate::name;
use crate::notice::Notice;
use crate::relative::RelativePath;
use crate::root::Places;
use crate::root::ResolveRootError;
use crate::settings::CheckSettingsError;
use crate::settings::LinkFolder;
use crate::settings::LinkReason;
use crate::walk;
use crate::walk::Listing;
use crate::walk::PAGE_SUFFIX;
use crate::walk::WalkError;

mod fence;
mod guest;

pub use crate::link::fence::FenceOwner;
pub use crate::link::fence::Noticed;
pub use crate::link::fence::SharedFence;

/// The host wiki's external folders and the guests found during one run.
#[derive(Debug)]
pub struct Links<'a> {
    root: &'a Path,
    folders: &'a [LinkFolder],
    places: Places<'a>,
    tzpath: &'a [PathBuf],
    git: &'a Git,
    guests: Mutex<GuestCache>,
}

impl<'a> Links<'a> {
    /// Creates a link checker for the resolved host `root`.
    ///
    /// Guest discovery is lazy. Guests share the host's home directories,
    /// time zone search path and Git configuration.
    pub fn new(
        root: &'a Path,
        folders: &'a [LinkFolder],
        places: Places<'a>,
        tzpath: &'a [PathBuf],
        git: &'a Git,
    ) -> Self {
        Self {
            root,
            folders,
            places,
            tzpath,
            git,
            guests: Mutex::default(),
        }
    }

    pub(crate) fn root(&self) -> &'a Path {
        self.root
    }

    pub(crate) fn folders(&self) -> &'a [LinkFolder] {
        self.folders
    }

    pub(crate) fn git(&self) -> &'a Git {
        self.git
    }

    /// Returns the most specific external folder containing the normalized
    /// absolute `path`, as in [`external_folder`].
    pub fn external_folder(&self, path: &Path) -> Option<&'a LinkFolder> {
        external_folder(self.folders, path)
    }

    /// Checks the inferred page itself. Adding `.md` to a listed folder's
    /// name can put the page beside the folder, outside the allowed tree.
    /// A file at a listed folder's own path counts as a missing checkout.
    pub(crate) fn external_page(&self, page: &Path) -> bool {
        !name::inside_root(self.root, page)
            && self
                .external_folder(page)
                .is_some_and(|folder| folder.joined.as_path() != page)
            && page.is_file()
    }

    /// Returns a guest's index target relative to the host, without `.md`.
    ///
    /// `joined` is a normalized absolute path outside the host. Returns
    /// `None` if no guest encloses it, it lacks an index or the guest's walk
    /// excludes it. Records Git warnings in `noticed`.
    ///
    /// # Errors
    ///
    /// Returns [`LinkWikiError::Home`] if discovery cannot locate the user's
    /// home, [`LinkWikiError::Settings`] for unreadable or invalid guest
    /// settings, [`LinkWikiError::Walk`] if the guest's walk fails or
    /// [`LinkWikiError::Interrupted`] if cancelled.
    pub fn external_index_target(
        &self,
        joined: &Path,
        context: Context<'_>,
        noticed: &mut Noticed,
    ) -> Result<Option<String>, LinkWikiError> {
        let Some(index) = self.guest_index(joined, context, noticed)? else {
            return Ok(None);
        };
        // Compute the relative path before stripping the suffix. The
        // host itself could be a folder named `_index` beside `_index.md`.
        let mut target = relpath(&index, self.root);
        if let Some(stem) = target.strip_suffix(PAGE_SUFFIX) {
            target.truncate(stem.len());
        }
        Ok(Some(target))
    }

    /// Suggests a host-relative spelling for a normalized absolute target.
    ///
    /// The target must be outside the host and under an existing external
    /// folder. Tries a page by stem, then a guest's directory index, then the
    /// file or folder itself. Missing targets and guest settings errors yield
    /// no suggestion. A direct check still reports the guest settings error.
    ///
    /// # Errors
    ///
    /// Propagates [`LinkWikiError::Home`], [`LinkWikiError::Walk`] and
    /// [`LinkWikiError::Interrupted`] from [`Self::external_index_target`].
    pub fn external_spelling(
        &self,
        reading: &Path,
        context: Context<'_>,
        noticed: &mut Noticed,
    ) -> Result<Option<String>, LinkWikiError> {
        if name::inside_root(self.root, reading) {
            return Ok(None);
        }
        let Some(folder) = self.external_folder(reading) else {
            return Ok(None);
        };
        if !folder.joined.is_dir() {
            return Ok(None);
        }
        let spelling = relpath(reading, self.root);
        if self.external_page(&page_path(reading)) {
            return Ok(Some(spelling));
        }
        match self.external_index_target(reading, context, noticed) {
            Ok(None) => Ok(reading.exists().then_some(spelling)),
            Err(LinkWikiError::Settings { .. }) => Ok(None),
            result => result,
        }
    }
}

/// A failure while checking a link against a guest wiki.
#[derive(Debug, thiserror::Error)]
pub enum LinkWikiError {
    /// The guest's settings cannot be read or fail validation.
    #[error("links.external wiki {}: {failure}", repr::py_repr(.folder))]
    Settings {
        /// The guest's folder, relative to the host's root.
        folder: String,
        /// The same diagnostic the guest would report for its own settings.
        failure: CheckSettingsError,
    },
    /// Discovery could not identify the user's personal settings folder.
    #[error(transparent)]
    Home(ResolveRootError),
    /// The guest's walk failed.
    #[error(transparent)]
    Walk(WalkError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(LinkWikiError, WalkError, Walk);
from_interruptible!(LinkWikiError, ResolveRootError, Home);

/// Returns the most specific configured folder containing `path`.
///
/// Matching uses the normalized absolute path, even if a checkout is
/// missing. A broader folder cannot take over the missing folder's links.
pub fn external_folder<'f>(folders: &'f [LinkFolder], path: &Path) -> Option<&'f LinkFolder> {
    // max_by_key keeps the last tie. The first configured folder wins.
    folders
        .iter()
        .rev()
        .filter(|folder| name::inside_root(&folder.joined, path))
        .max_by_key(|folder| folder.joined.components().count())
}

/// Rejects external folders that resolve back into the host wiki.
///
/// This check follows symlinks in the checkout, so only `lint` and `init`
/// run it. Settings validation is independent of the checkout.
///
/// # Errors
///
/// Returns [`CheckSettingsError::LinkFolder`] for the first alias.
pub fn refuse_aliased_link_folders(
    root: &Path,
    folders: &[LinkFolder],
) -> Result<(), CheckSettingsError> {
    for folder in folders {
        if name::inside_root(root, &resolved(&folder.joined)) {
            return Err(CheckSettingsError::LinkFolder {
                folder: folder.folder.clone(),
                reason: LinkReason::Alias,
            });
        }
    }
    Ok(())
}

/// Returns one notice per missing external folder, in configuration order.
pub fn missing_link_folders(folders: &[LinkFolder]) -> Vec<Notice> {
    folders
        .iter()
        .filter(|folder| !folder.joined.is_dir())
        .map(|folder| Notice::LinkFolderMissing {
            folder: folder.folder.clone(),
        })
        .collect()
}

/// Suggests the narrowest external folder that would admit `joined`.
///
/// Uses the target directory or the target's parent. If a file blocks the
/// path, uses that file's parent. Returns `None` for the filesystem root,
/// a spelling containing NUL or a backslash, or a path back into the host.
pub fn outside_entry(root: &Path, joined: &Path) -> Option<String> {
    let nearest;
    let folder = if joined.is_dir() {
        joined
    } else {
        let folder = parent(joined);
        nearest = existing_prefix(folder, Path::exists);
        if nearest.is_dir() {
            folder
        } else {
            parent(&nearest)
        }
    };
    if parent(folder) == folder {
        return None;
    }
    let spelling = relpath(folder, root);
    if spelling.contains(['\0', '\\']) || name::inside_root(root, &resolved(folder)) {
        return None;
    }
    Some(spelling)
}

/// Why the walk skipped an index row's target that still exists on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipCause {
    /// The target is a symlink.
    Link,
    /// The configured pattern that excludes the target or an ancestor.
    Pattern(String),
    /// Git ignores the target or an ancestor.
    Gitignore,
}

/// Returns the first reason the walk skips an index row's target.
///
/// Checks the literal target and its page form, ignoring any form outside
/// the root. A symlink in either form takes priority over all exclude
/// patterns, and patterns take priority over Git. Git warnings go to `notices`.
///
/// # Errors
///
/// Returns [`WalkError::Settings`] for invalid exclude settings or propagates
/// a failure from the Git ignore check.
pub fn skip_cause(
    listing: &mut Listing<'_>,
    target: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Option<SkipCause>, WalkError> {
    let root = listing.root().to_path_buf();
    let mut probes = Vec::new();
    for name in [target, &format!("{target}{PAGE_SUFFIX}")] {
        let probe = joined(&root, name);
        if !name::inside_root(&root, &probe) {
            continue;
        }
        // A dangling symlink still counts.
        let Ok(metadata) = fs::symlink_metadata(&probe) else {
            continue;
        };
        if metadata.is_symlink() {
            return Ok(Some(SkipCause::Link));
        }
        probes.push(probe);
    }
    let paths = probes
        .iter()
        .map(|probe| name::relpath(&root, probe).as_bytes());
    for path in paths.clone() {
        if let Some(pattern) = listing.excluded_by(path)? {
            return Ok(Some(SkipCause::Pattern(pattern.to_owned())));
        }
    }
    for path in paths {
        if listing.is_gitignored(path, context, notices)? {
            return Ok(Some(SkipCause::Gitignore));
        }
    }
    Ok(None)
}

/// Returns the root-relative spelling for a normalized target inside the wiki.
///
/// The root always links to its index. Elsewhere, checks for a page by
/// stem, then an indexed folder, then an existing file or folder. Returns
/// `None` if nothing matches.
///
/// # Errors
///
/// Propagates errors from [`Listing::is_indexed_dir`].
pub fn root_relative_form(
    listing: &mut Listing<'_>,
    resolved: &Path,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Option<String>, WalkError> {
    // Even before `update` creates the index, adding `.md` to the root
    // would name a file beside the wiki.
    if resolved.as_os_str() == listing.root().as_os_str() {
        return Ok(Some(walk::index_stem().to_owned()));
    }
    let relative = text(name::relpath(listing.root(), resolved));
    if page_path(resolved).is_file() {
        return Ok(Some(relative.to_owned()));
    }
    if resolved.is_dir() && listing.is_indexed_dir(relative.as_bytes(), context, notices)? {
        return Ok(Some(format!("{relative}/{}", walk::index_stem())));
    }
    Ok(resolved.exists().then(|| relative.to_owned()))
}

/// Interprets `target` from the folder containing `page`.
///
/// Returns its [`root_relative_form`] or `None` if it leaves the wiki.
///
/// # Errors
///
/// Propagates errors from [`root_relative_form`].
pub fn canonical_link_target(
    listing: &mut Listing<'_>,
    page: &RelativePath,
    target: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Option<String>, WalkError> {
    let root = listing.root();
    let path = if page.is_root() {
        root.to_path_buf()
    } else {
        root.join(page.as_str())
    };
    let resolved = joined(parent(&path), target);
    if !name::inside_root(root, &resolved) {
        return Ok(None);
    }
    root_relative_form(listing, &resolved, context, notices)
}

/// Joins `target` to `base` and normalizes it without resolving symlinks.
///
/// An absolute target replaces the base. Parent components stop at the
/// root, and exactly two leading slashes form a distinct root.
pub fn joined(base: &Path, target: &str) -> PathBuf {
    let (anchor, names) = name::parts(target.as_bytes());
    let (anchor, mut kept) = if anchor.is_empty() {
        let (anchor, base) = name::parts(base.as_os_str().as_bytes());
        (anchor, base.collect::<Vec<_>>())
    } else {
        (anchor, Vec::new())
    };
    for part in names {
        if part == b".." {
            kept.pop();
        } else {
            kept.push(part);
        }
    }
    let mut bytes = anchor.to_vec();
    bytes.extend(kept.join(&b'/'));
    PathBuf::from(OsString::from_vec(bytes))
}

/// Spells `path` relative to `start`, as in Python's `os.path.relpath`.
///
/// Both paths are normalized and absolute. Their shared prefix can contain
/// non-UTF-8 names because it never appears in the relative path.
///
/// # Panics
///
/// Panics if the new names contributed by `path` are not UTF-8.
pub fn relpath(path: &Path, start: &Path) -> String {
    fn names(path: &Path) -> impl Iterator<Item = &[u8]> {
        path.as_os_str()
            .as_bytes()
            .split(|&byte| byte == b'/')
            .filter(|name| !name.is_empty())
    }

    let mut path = names(path).peekable();
    let mut start = names(start).peekable();
    while path.peek().is_some() && path.peek() == start.peek() {
        path.next();
        start.next();
    }
    let mut parts = Vec::new();
    parts.extend(start.map(|_| ".."));
    parts.extend(path.map(|part| text(OsStr::from_bytes(part))));
    if parts.is_empty() {
        return ".".to_owned();
    }
    parts.join("/")
}

fn text(path: &OsStr) -> &str {
    path.to_str()
        .expect("a path spelled past a root should be a link's text")
}

/// Finds the deepest prefix satisfying `accepts`.
///
/// An unclosed link can swallow a whole page. Walking down from the root
/// avoids rebuilding thousands of missing ancestors from the end.
fn existing_prefix(path: &Path, accepts: fn(&Path) -> bool) -> PathBuf {
    let (anchor, names) = name::parts(path.as_os_str().as_bytes());
    let mut prefix = PathBuf::from(OsStr::from_bytes(anchor));
    for part in names {
        let candidate = prefix.join(OsStr::from_bytes(part));
        if !accepts(&candidate) {
            break;
        }
        prefix = candidate;
    }
    prefix
}

/// Preserves the anchor, including a leading `//`, even for the root itself.
fn parent(path: &Path) -> &Path {
    let bytes = path.as_os_str().as_bytes();
    let (anchor, _) = name::parts(bytes);
    let cut = bytes
        .iter()
        .rposition(|&byte| byte == b'/')
        .unwrap_or_default()
        .max(anchor.len());
    Path::new(OsStr::from_bytes(&bytes[..cut]))
}

fn page_path(path: &Path) -> PathBuf {
    let mut page = path.as_os_str().to_os_string();
    page.push(PAGE_SUFFIX);
    PathBuf::from(page)
}

fn resolved(path: &Path) -> PathBuf {
    path::realpath(path, Path::new("/"))
        .expect("a path the file system was asked about should hold no NUL")
}
