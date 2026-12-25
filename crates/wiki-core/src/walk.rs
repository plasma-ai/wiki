//! A cached directory listing and the wiki tree selected from it.
//!
//! Walks, planners and Git's ignore probe share each folder's first listing,
//! including errors and raw file names. Only managed paths must be UTF-8.
//! Exclusion patterns can still match the parent of an undecodable entry,
//! and Git can ignore the entry by its bytes.

use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::ffi::OsStringExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::str;
use std::sync::Arc;

use wiki_pytext::codec;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;

use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::exclusion::Exclusions;
use crate::git::Git;
use crate::git::InputError;
use crate::git::IrregularInput;
use crate::notice::Notice;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::Settings;
use crate::timing::Stage;
use crate::walk::index::IndexAlias;
use crate::walk::index::IndexLookup;

mod fence;
mod index;

pub(crate) use crate::walk::index::IndexChecks;

/// The index file name in every wiki folder.
pub const INDEX: &str = "_index.md";

/// The case-sensitive suffix of a Markdown page.
pub(crate) const PAGE_SUFFIX: &str = ".md";

/// The managed folders and files of a wiki and the entries excluded along the way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    /// Folders in depth-first order, with parents before children and
    /// siblings sorted by name.
    pub folders: Vec<Folder>,
    /// Exclusions in the order the walk encountered them.
    pub excluded: Vec<Excluded>,
}

impl Tree {
    /// Returns each folder's index followed by its pages, in walk order.
    ///
    /// Paths are relative to the wiki root. With `all_files`, the list also
    /// includes files without the Markdown suffix.
    pub fn search_files(self, all_files: bool) -> Vec<RelativePath> {
        let capacity: usize = self
            .folders
            .iter()
            .map(|folder| usize::from(folder.index) + folder.files.len())
            .sum();
        let mut files = Vec::with_capacity(capacity);
        for folder in self.folders {
            if folder.index {
                files.push(RelativePath::walked(index_path(folder.path.as_str())));
            }
            files.extend(
                folder
                    .files
                    .into_iter()
                    .filter(|file| all_files || is_page(file.as_str())),
            );
        }
        files
    }

    /// Returns the Markdown pages in walk order, excluding folder indexes.
    pub(crate) fn markdown_pages(&self) -> Vec<&RelativePath> {
        self.folders
            .iter()
            .flat_map(|folder| &folder.files)
            .filter(|file| is_page(file.as_str()))
            .collect()
    }
}

/// A folder and its managed entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// The folder's path relative to the wiki root.
    pub path: RelativePath,
    /// Whether the file system finds an index file, possibly through a
    /// symlink or an alternate spelling on a case-insensitive volume.
    pub index: bool,
    /// Child folders, including any that disappear before their own visit.
    pub folders: Vec<RelativePath>,
    /// Regular files other than the index, including non-Markdown files.
    pub files: Vec<RelativePath>,
}

/// An entry omitted from a folder's managed files and folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excluded {
    /// The path relative to the wiki root, which may contain non-UTF-8 bytes.
    pub path: PathBuf,
    /// The first matching exclusion rule.
    pub cause: Cause,
}

/// Exclusion rules in the order the walk applies them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// The folder's index, reported separately in [`Folder::index`].
    Index,
    /// A name starting with a dot.
    Dot,
    /// A symlink to a file or folder.
    Link,
    /// The first configured pattern matching the entry or an ancestor.
    Pattern(String),
    /// Git ignores the entry or an ancestor.
    Gitignore,
}

/// A failure while listing or checking the wiki tree.
#[derive(Debug, thiserror::Error)]
pub enum WalkError {
    /// A name the wiki would manage is not valid UTF-8.
    #[error(
        "{}: name is not valid UTF-8 at byte {at}; rename it in UTF-8, or have git ignore it",
        path::diagnostic(.path)
    )]
    NotUtf8 {
        /// The entry, relative to the wiki's root.
        path: PathBuf,
        /// Byte offset of the first decoding error in the path.
        at: usize,
    },
    /// A directory listing failed. The diagnostic follows Python's `OSError`.
    #[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
    ListFolder {
        /// The folder.
        path: PathBuf,
        /// The error of the listing.
        error: io::Error,
    },
    /// Git cannot start (except when missing), or a pipe to it fails.
    #[error(transparent)]
    Git(RunChildError),
    /// The exclude settings fail validation on first use.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// An index is a special file, such as a FIFO that would block a read.
    #[error("Cannot read {} (not a regular file).", path::diagnostic(.path))]
    IndexNotFile {
        /// The index, relative to the wiki's root.
        path: PathBuf,
    },
    /// An index symlink is broken. Treating it as absent would let a
    /// placeholder index replace it.
    #[error("Cannot read {} (a broken link).", path::diagnostic(.path))]
    IndexBrokenLink {
        /// The index, relative to the wiki's root.
        path: PathBuf,
    },
    /// An index is the same file as another index or a file the walk
    /// keeps. A run would read and write one file under two names.
    #[error(
        "Cannot read {} (the same file as {}).",
        path::diagnostic(.index),
        path::diagnostic(.file)
    )]
    IndexNotOwn {
        /// The index, relative to the wiki's root.
        index: PathBuf,
        /// The file, relative to the wiki's root.
        file: PathBuf,
    },
    /// Replacing a symlinked index could copy an unmanaged file into the wiki.
    #[error("Cannot read {} (a symlink).", path::diagnostic(.path))]
    IndexLink {
        /// The index, relative to the wiki's root.
        path: PathBuf,
    },
    /// An ignore file is a FIFO that would block Git.
    #[error(transparent)]
    Input(IrregularInput),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

impl From<InputError> for WalkError {
    fn from(error: InputError) -> Self {
        match error {
            InputError::NotFile(irregular) => Self::Input(irregular),
            InputError::Git(error) => error.into(),
        }
    }
}

from_interruptible!(WalkError, RunChildError, Git);

/// A wiki's directory listings and Git ignore rules, loaded on demand.
#[derive(Debug)]
pub struct Listing<'a> {
    root: PathBuf,
    patterns: PatternSource<'a>,
    git: &'a Git,
    /// Root-relative paths as bytes, including names that cannot be decoded.
    folders: HashMap<Vec<u8>, Listed>,
    fence: Option<Arc<HashSet<Vec<u8>>>>,
    /// Git matches both the root and its index.
    ignored: bool,
    /// This listing consulted the fence, even if another listing built it.
    fence_asked: bool,
    /// The run has already warned that Git's rules are unavailable.
    warned: bool,
}

/// The source of a wiki's exclusion patterns.
#[derive(Debug, Clone, Copy)]
pub enum PatternSource<'a> {
    /// Read and validate the exclude block only when testing the first path.
    Settings(&'a Settings),
    /// Use patterns already read.
    Patterns(&'a Exclusions),
}

/// A folder's first listing. Keep failures so a Git probe can skip the
/// folder and the walk can report the same failure if it reaches it.
#[derive(Debug)]
enum Listed {
    Entries(Arc<[Entry]>),
    Absent,
    Failed { path: PathBuf, error: io::Error },
}

impl Listed {
    fn entries(&self) -> Result<Option<&Arc<[Entry]>>, WalkError> {
        match self {
            Self::Entries(entries) => Ok(Some(entries)),
            Self::Absent => Ok(None),
            Self::Failed { path, error } => Err(WalkError::ListFolder {
                path: path.clone(),
                // Preserve the OS error number when replaying a failure.
                error: error.raw_os_error().map_or_else(
                    || io::Error::new(error.kind(), error.to_string()),
                    io::Error::from_raw_os_error,
                ),
            }),
        }
    }
}

/// A directory entry as listed, before following any symlink.
#[derive(Debug)]
struct Entry {
    name: OsString,
    kind: Option<fs::FileType>,
}

#[derive(Debug)]
enum Verdict {
    Keep(RelativePath),
    Exclude(Cause),
}

impl<'a> Listing<'a> {
    /// Creates an empty listing for a resolved wiki root without reading it.
    pub fn new(root: PathBuf, patterns: PatternSource<'a>, git: &'a Git) -> Self {
        Self {
            root,
            patterns,
            git,
            folders: HashMap::new(),
            fence: None,
            ignored: false,
            fence_asked: false,
            warned: false,
        }
    }

    /// Creates a listing for the wiki whose settings supply its exclusion patterns.
    ///
    /// The exclude block is read only when a path needs to be tested.
    pub fn from_settings(settings: &'a Settings, git: &'a Git) -> Self {
        Self::new(
            settings.root().to_path_buf(),
            PatternSource::Settings(settings),
            git,
        )
    }

    /// Starts a fresh directory cache while sharing the run's Git probe.
    pub(crate) fn relisted(&self) -> Self {
        Self {
            fence: self.fence.clone(),
            ignored: self.ignored,
            warned: self.warned,
            ..Self::new(self.root.clone(), self.patterns, self.git)
        }
    }

    /// Lists folders and probes ignore rules afresh after creating an
    /// index. The old fence covers only the names the old listing held.
    pub(crate) fn refresh(&mut self) {
        self.folders.clear();
        self.fence = None;
        self.ignored = false;
        self.fence_asked = false;
    }

    /// Returns the wiki's root, resolved.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the Git client for this run.
    pub(crate) fn git(&self) -> &'a Git {
        self.git
    }

    /// Time a command's walk separately from lookups made during name resolution.
    pub(crate) fn timed_walk(
        &mut self,
        scope: &RelativePath,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<Tree, WalkError> {
        context
            .time(|| Stage::Walk, || self.walk(scope, context))
            .into_result(notices)
    }

    /// Walks the managed folders below `scope`, visiting parents before children.
    ///
    /// All paths, patterns and Git rules are relative to the wiki root.
    /// Missing folders contribute no subtree. A folder with read permission
    /// but no search permission appears empty. The first entry needing Git
    /// triggers a single probe and, if a repository's rules are unavailable,
    /// a warning. Notices survive a later failure.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::ListFolder`] for a failed listing,
    /// [`WalkError::NotUtf8`] for an undecodable managed name, or
    /// [`WalkError::Settings`] for invalid exclude settings. An unsafe index
    /// returns [`WalkError::IndexNotFile`], [`WalkError::IndexBrokenLink`],
    /// [`WalkError::IndexNotOwn`] or [`WalkError::IndexLink`]. Also returns
    /// the errors of [`Self::fence`] and [`WalkError::Interrupted`] on cancellation.
    pub fn walk(&mut self, scope: &RelativePath, context: Context<'_>) -> Run<Tree, WalkError> {
        Run::collect(|notices| {
            let mut tree = Tree {
                folders: Vec::new(),
                excluded: Vec::new(),
            };
            let mut aliases = Vec::new();
            let mut stack = vec![scope.clone()];
            while let Some(folder) = stack.pop() {
                let Some(kept) = self.entries(
                    folder,
                    context,
                    notices,
                    Some(&mut tree.excluded),
                    &mut aliases,
                )?
                else {
                    continue;
                };
                stack.extend(kept.folders.iter().rev().cloned());
                tree.folders.push(kept);
            }
            index::verify(&self.root, &tree.folders, &aliases)?;
            Ok(tree)
        })
    }

    /// Checks the whole wiki before a scoped write can change any files.
    ///
    /// The counts refresh needs a full walk after the write. Reject unsafe
    /// indexes and undecodable names now and reuse the tree on success.
    /// Defer unrelated failures to the refresh, preserving error order.
    /// The caller probes Git first so its warning is not lost here.
    ///
    /// A new file in an already listed folder is visible only on a fresh walk.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::NotUtf8`], [`WalkError::IndexNotFile`],
    /// [`WalkError::IndexBrokenLink`], [`WalkError::IndexNotOwn`] or
    /// [`WalkError::IndexLink`] for the first such name or index in the
    /// walk's order, and
    /// [`WalkError::Interrupted`] where `context` asks the run to stop.
    pub(crate) fn refuse_unwalkable(
        &mut self,
        context: Context<'_>,
    ) -> Result<Option<Tree>, WalkError> {
        match self.walk(&RelativePath::root(), context).result {
            Ok(tree) => Ok(Some(tree)),
            Err(
                error @ (WalkError::NotUtf8 { .. }
                | WalkError::IndexNotFile { .. }
                | WalkError::IndexBrokenLink { .. }
                | WalkError::IndexNotOwn { .. }
                | WalkError::IndexLink { .. }
                | WalkError::Interrupted(_)),
            ) => Err(error),
            Err(_) => Ok(None),
        }
    }

    /// Lists one folder's managed entries, or returns `None` if it is gone.
    ///
    /// Reuses the first listing of the folder. A folder with read permission
    /// but no search permission appears empty.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::walk`] for this folder. A symlink
    /// to a regular index file is left for the reader to check. Notices
    /// emitted before the failure stay in the [`Run`].
    pub fn find_entries(
        &mut self,
        folder: &RelativePath,
        context: Context<'_>,
    ) -> Run<Option<Folder>, WalkError> {
        Run::collect(|notices| {
            let mut aliases = Vec::new();
            let found = self
                .list_folder(folder, context, &mut aliases)
                .into_result(notices)?;
            if aliases.iter().any(|index| !index.link) {
                index::verify(&self.root, found.as_slice(), &aliases)?;
            }
            Ok(found)
        })
    }

    /// Single-folder callers need the kept entries and any suspect index,
    /// but only a full walk reports the excluded paths.
    fn list_folder(
        &mut self,
        folder: &RelativePath,
        context: Context<'_>,
        aliases: &mut Vec<IndexAlias>,
    ) -> Run<Option<Folder>, WalkError> {
        Run::collect(|notices| self.entries(folder.clone(), context, notices, None, aliases))
    }

    /// Classifies one folder in listing order, then checks its index.
    fn entries(
        &mut self,
        folder: RelativePath,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
        mut excluded: Option<&mut Vec<Excluded>>,
        aliases: &mut Vec<IndexAlias>,
    ) -> Result<Option<Folder>, WalkError> {
        context.check_interrupt()?;
        // A lazy Git probe can list other folders while we classify these
        // entries, so share the listing independently of the cache borrow.
        let Some(entries) = self.list(folder.as_str().as_bytes()).entries()?.cloned() else {
            return Ok(None);
        };
        let mut kept = Folder {
            path: folder,
            index: false,
            folders: Vec::new(),
            files: Vec::new(),
        };
        let Some(index) = IndexLookup::new(&self.root, &kept.path) else {
            return Ok(Some(kept));
        };
        for entry in entries.iter() {
            let relative = joined(kept.path.as_str().as_bytes(), entry.name.as_bytes());
            // A link contributes an exclusion only if its target is a
            // regular file or directory. Never descend through it.
            let Some(kind) = entry.target(&self.root, &relative) else {
                continue;
            };
            if !(kind.is_dir() || kind.is_file()) {
                continue;
            }
            let verdict = if kind.is_file() && entry.name == INDEX {
                kept.index = true;
                Verdict::Exclude(Cause::Index)
            } else {
                self.verdict(entry, &relative, &kept.path, context, notices)?
            };
            match verdict {
                Verdict::Exclude(cause) => {
                    if let Some(excluded) = &mut excluded {
                        excluded.push(Excluded {
                            path: PathBuf::from(OsString::from_vec(relative)),
                            cause,
                        });
                    }
                }
                Verdict::Keep(path) if kind.is_dir() => kept.folders.push(path),
                Verdict::Keep(path) => kept.files.push(path),
            }
        }
        index.check(&mut kept, aliases)?;
        Ok(Some(kept))
    }

    fn verdict(
        &mut self,
        entry: &Entry,
        relative: &[u8],
        folder: &RelativePath,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<Verdict, WalkError> {
        if entry.name.as_bytes().starts_with(b".") {
            return Ok(Verdict::Exclude(Cause::Dot));
        }
        if entry.is_link() {
            return Ok(Verdict::Exclude(Cause::Link));
        }
        // A pattern can exclude an undecodable name only by its folder.
        // Git still gets the raw bytes before we report a decoding error.
        let decoded = str::from_utf8(relative);
        let tested = decoded.unwrap_or(folder.as_str());
        if let Some(pattern) = self.exclusions()?.excluded_by(tested) {
            return Ok(Verdict::Exclude(Cause::Pattern(pattern.to_owned())));
        }
        if self.is_gitignored(relative, context, notices)? {
            return Ok(Verdict::Exclude(Cause::Gitignore));
        }
        let text = decoded.map_err(|error| WalkError::NotUtf8 {
            path: PathBuf::from(OsStr::from_bytes(relative)),
            at: error.valid_up_to(),
        })?;
        Ok(Verdict::Keep(RelativePath::walked(text.to_owned())))
    }

    /// Returns whether the walk can reach `relative` from the root.
    ///
    /// Every ancestor must pass the same exclusions as the folder itself.
    /// The empty path denotes the root. Git warnings go into `notices`.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::Settings`] for invalid exclude settings and
    /// the errors of [`Self::fence`].
    pub fn is_indexed_dir(
        &mut self,
        relative: &[u8],
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<bool, WalkError> {
        if relative.is_empty() {
            return Ok(true);
        }
        let mut current = Vec::new();
        for part in relative.split(|&byte| byte == b'/') {
            current = joined(&current, part);
            if self.is_excluded_dir(&current, context, notices)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Checks the final name for a dot or symlink, then applies pattern
    /// and Git rules to the full path.
    pub(crate) fn is_excluded_dir(
        &mut self,
        relative: &[u8],
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<bool, WalkError> {
        let name = relative
            .rsplit(|&byte| byte == b'/')
            .next()
            .unwrap_or_default();
        if name.starts_with(b".") || self.absolute(relative).is_symlink() {
            return Ok(true);
        }
        if self.excluded_by(relative)?.is_some() {
            return Ok(true);
        }
        self.is_gitignored(relative, context, notices)
    }

    /// Tests the longest UTF-8 ancestor when the path cannot be decoded.
    pub(crate) fn excluded_by(&mut self, relative: &[u8]) -> Result<Option<&'a str>, WalkError> {
        let exclusions = self.exclusions()?;
        let mut tested = relative;
        loop {
            if let Ok(text) = str::from_utf8(tested) {
                return Ok(exclusions.excluded_by(text));
            }
            tested = parent(tested);
        }
    }

    /// Borrows all names, including excluded entries, for path resolution.
    pub(crate) fn names(
        &mut self,
        relative: &[u8],
    ) -> Result<impl Iterator<Item = &[u8]> + Clone, WalkError> {
        let entries = self.list(relative).entries()?.map_or(&[][..], Arc::as_ref);
        Ok(entries.iter().map(|entry| entry.name.as_bytes()))
    }

    /// Returns what the folder `relative` holds, listing it the first time
    /// it is asked for.
    fn list(&mut self, relative: &[u8]) -> &Listed {
        if !self.folders.contains_key(relative) {
            let path = self.absolute(relative);
            let listed = match read(&path) {
                Ok(entries) => Listed::Entries(entries.into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Listed::Absent,
                Err(error) => Listed::Failed { path, error },
            };
            self.folders.insert(relative.to_vec(), listed);
        }
        &self.folders[relative]
    }

    /// Records successful validation so the Git probe can skip excluded trees.
    fn exclusions(&mut self) -> Result<&'a Exclusions, WalkError> {
        match self.patterns {
            PatternSource::Settings(settings) => {
                let exclusions = &settings.exclude().map_err(WalkError::Settings)?.exclusions;
                self.patterns = PatternSource::Patterns(exclusions);
                Ok(exclusions)
            }
            PatternSource::Patterns(exclusions) => Ok(exclusions),
        }
    }

    /// Keeps the root free of a trailing separator in diagnostics.
    fn absolute(&self, relative: &[u8]) -> PathBuf {
        if relative.is_empty() {
            return self.root.clone();
        }
        self.root.join(OsStr::from_bytes(relative))
    }
}

impl Entry {
    fn is_link(&self) -> bool {
        self.kind.is_some_and(|kind| kind.is_symlink())
    }

    fn target(&self, root: &Path, relative: &[u8]) -> Option<fs::FileType> {
        if self.is_link() {
            let path = root.join(OsStr::from_bytes(relative));
            return fs::metadata(path).ok().map(|metadata| metadata.file_type());
        }
        self.kind
    }
}

/// Sorts entries by the code points Python sees after `os.fsdecode`.
fn read(path: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        entries.push(Entry {
            name: entry.file_name(),
            kind: entry.file_type().ok(),
        });
    }
    // Byte order agrees with code-point order only when every name is
    // UTF-8. Python maps each undecodable byte to a surrogate.
    let all_utf8 = entries.iter().all(|entry| {
        let bytes = entry.name.as_bytes();
        bytes.is_ascii() || str::from_utf8(bytes).is_ok()
    });
    if all_utf8 {
        entries.sort_unstable_by(|left, right| left.name.as_bytes().cmp(right.name.as_bytes()));
    } else {
        entries.sort_by(|left, right| {
            codec::decode_surrogateescape(left.name.as_bytes())
                .cmp(codec::decode_surrogateescape(right.name.as_bytes()))
        });
    }
    Ok(entries)
}

/// Returns the root-relative index path for a folder, including the root.
pub(crate) fn index_path(folder: &str) -> String {
    if folder.is_empty() {
        INDEX.to_owned()
    } else {
        format!("{folder}/{INDEX}")
    }
}

/// Returns the index name as it appears in a wiki link.
pub(crate) fn index_stem() -> &'static str {
    INDEX.strip_suffix(PAGE_SUFFIX).expect("an index is a page")
}

/// Uses the same suffix rules as Python's `pathlib`, including leading dots.
pub(crate) fn is_page(path: &str) -> bool {
    PurePath::suffix_of(path) == PAGE_SUFFIX
}

/// Distinguishes a broken symlink from a target we lack permission to read.
pub(crate) fn is_broken_link(path: &Path, error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP)
    ) && fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink())
}

/// Returns the path of `name` in the folder `folder`, both relative to the
/// root.
pub(crate) fn joined(folder: &[u8], name: &[u8]) -> Vec<u8> {
    if folder.is_empty() {
        return name.to_vec();
    }
    let mut relative = Vec::with_capacity(folder.len() + 1 + name.len());
    relative.extend_from_slice(folder);
    relative.push(b'/');
    relative.extend_from_slice(name);
    relative
}

/// Returns the folder `relative` is in, empty below the root.
pub(crate) fn parent(relative: &[u8]) -> &[u8] {
    relative
        .iter()
        .rposition(|&byte| byte == b'/')
        .map_or(&[], |at| &relative[..at])
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    /// Checks that a child lost between the parent and child listings stays
    /// in the parent but contributes no subtree, and its sibling is still visited.
    #[test]
    fn child_disappears_during_the_walk() -> anyhow::Result<()> {
        static RUNNING: AtomicBool = AtomicBool::new(false);
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir_all(root.join("gone/child"))?;
        fs::create_dir(root.join("kept"))?;
        let exclusions = Exclusions::new(Vec::new());
        let git = Git::new([(OsString::from("PATH"), OsString::from("/nonexistent"))]);
        let mut listing = Listing::new(
            root.to_path_buf(),
            PatternSource::Patterns(&exclusions),
            &git,
        );

        // Classifying the parent would list the subtree for Git too.
        listing.list(b"");
        fs::remove_dir_all(root.join("gone"))?;
        let run = listing.walk(&RelativePath::root(), Context::new(&RUNNING));
        let tree = run.result?;
        let paths: Vec<_> = tree
            .folders
            .iter()
            .map(|folder| folder.path.as_str())
            .collect();
        assert_eq!(paths, ["", "kept"]);
        assert_eq!(
            tree.folders[0].folders,
            [RelativePath::new("gone")?, RelativePath::new("kept")?]
        );
        assert!(run.notices.is_empty(), "{:?}", run.notices);
        Ok(())
    }
}
