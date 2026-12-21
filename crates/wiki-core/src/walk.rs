//! The walk of a wiki's tree: the folders and files it manages, as v1's
//! `Wiki` finds them (`_walk` and the functions it calls), from one listing
//! of the tree.
//!
//! v1 lists a folder each time it asks about it, and lists the whole tree
//! once more for its gitignore fence. The engine lists each folder once, the
//! first time it is asked about, and keeps the listing, raw bytes and all,
//! for every later question: the walk, the fence's candidates and a
//! planner's view of a folder. So a folder another process changes during a
//! run is seen as it was first listed, where v1 may see it twice, each time
//! otherwise.
//!
//! The walk then classifies each entry of a folder it reaches in memory, in
//! v1's order: an index, a name that opens with a dot, a link, an exclude
//! pattern, and the fence. A name that is not UTF-8 is managed only where
//! none of these takes it out. Refuse it before writing an invalid name. The
//! patterns are matched against such a path's folder alone, which is text,
//! so a name that only a pattern for the name itself would take out is
//! refused too. The fence reads a path's bytes, so a name under an excluded
//! folder or one that git ignores is never decoded.

use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::MetadataExt as _;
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
use crate::git;
use crate::git::Git;
use crate::git::IgnoreProbe;
use crate::git::InputError;
use crate::git::IrregularInput;
use crate::notice::Notice;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::Settings;

/// The index of every folder of a wiki, as v1's `WIKI_INDEX` names it.
pub const INDEX: &str = "_index.md";

/// The folders and files a walk reaches, as v1's `_walk` gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    /// The folders, in pre-order: each before the folders below it, and the
    /// folders of one folder in the order Python sorts their names.
    pub folders: Vec<Folder>,
    /// The entries of those folders that the walk takes out, in the order
    /// it meets them.
    pub excluded: Vec<Excluded>,
}

impl Tree {
    /// Returns the files of the tree that a search reads, as v1's
    /// `_search_files` lists them: each folder's index where it holds one,
    /// then its pages, the files whose suffix is `.md`, or every file it
    /// keeps where `all_files` asks, folder by folder in the walk's order.
    ///
    /// Each path moves out of the tree as the walk spells it, relative to
    /// the wiki's root.
    pub fn search_files(self, all_files: bool) -> Vec<RelativePath> {
        let capacity: usize = self
            .folders
            .iter()
            .map(|folder| usize::from(folder.index) + folder.files.len())
            .sum();
        let mut files = Vec::with_capacity(capacity);
        for folder in self.folders {
            if folder.index {
                files.push(RelativePath::walked(if folder.path.is_root() {
                    INDEX.to_owned()
                } else {
                    format!("{}/{INDEX}", folder.path)
                }));
            }
            files.extend(
                folder
                    .files
                    .into_iter()
                    .filter(|file| all_files || (PurePath::suffix_of(file.as_str()) == ".md")),
            );
        }
        files
    }

    /// Returns borrowed references to every Markdown page (excluding
    /// `_index.md`) in the tree, without cloning paths or constructing index
    /// paths.
    pub(crate) fn markdown_pages(&self) -> Vec<&RelativePath> {
        let capacity: usize = self.folders.iter().map(|folder| folder.files.len()).sum();
        let mut pages = Vec::with_capacity(capacity);
        for folder in &self.folders {
            pages.extend(
                folder
                    .files
                    .iter()
                    .filter(|file| PurePath::suffix_of(file.as_str()) == ".md"),
            );
        }
        pages
    }
}

/// One folder a walk reaches, with what the walk keeps of its listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// The folder.
    pub path: RelativePath,
    /// Whether the folder holds its index, a file or a link to one. The
    /// file system may find it under an alternate spelling on a volume
    /// that folds case or otherwise aliases names.
    pub index: bool,
    /// The folders in it that the walk keeps, as v1's `_find_entries` gives
    /// them: a folder that is gone before the walk lists it is among them,
    /// and has no entry of its own in the walk.
    pub folders: Vec<RelativePath>,
    /// The files in it that the walk keeps, its pages and the files that
    /// are no page.
    pub files: Vec<RelativePath>,
}

/// An entry of a folder the walk reaches that the walk takes out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excluded {
    /// The entry, relative to the wiki's root, as its bytes.
    pub path: PathBuf,
    /// Why the walk takes it out.
    pub cause: Cause,
}

/// Why a walk takes an entry out, in the order v1 asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// A file named as an index, which belongs to its folder.
    Index,
    /// A name that opens with a dot.
    Dot,
    /// A link, which the walk never follows.
    Link,
    /// The exclude pattern, as written, that names the entry or a folder
    /// above it.
    Pattern(String),
    /// The fence holds the entry or a folder above it.
    Gitignore,
}

/// The failure of [`Listing::walk`] and [`Listing::fence`].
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
        /// Where in it the first byte that does not decode is.
        at: usize,
    },
    /// A folder the walk reaches cannot be listed, as Python's `OSError` of
    /// the listing words it, with the folder.
    #[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
    ListFolder {
        /// The folder.
        path: PathBuf,
        /// The error of the listing.
        error: io::Error,
    },
    /// git cannot be run for a reason other than a missing file (see
    /// [`Git::run`]), or a pipe to it fails.
    #[error(transparent)]
    Git(RunChildError),
    /// The settings' exclude block fails its check, which the walk meets
    /// where v1 first reads the patterns.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// A folder's index is no regular file, such as a FIFO, whose read
    /// would wait for a writer, in the words the settings file is refused
    /// in.
    #[error("Cannot read {} (not a regular file).", path::diagnostic(.path))]
    IndexNotFile {
        /// The index, relative to the wiki's root.
        path: PathBuf,
    },
    /// A folder's index is a link that reaches no file, because its target
    /// is missing, it loops or its path runs through a file, which a run
    /// would sweep into a placeholder index.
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
    /// A folder's index is a symlink to a file the walk does not keep, such
    /// as one outside the wiki or in `.git`, whose text a run would copy
    /// into the regular index it writes in the link's place.
    #[error("Cannot read {} (a symlink).", path::diagnostic(.path))]
    IndexLink {
        /// The index, relative to the wiki's root.
        path: PathBuf,
    },
    /// An ignore file the fence's probe reads is a FIFO, whose read would
    /// wait for a writer.
    #[error(transparent)]
    Input(IrregularInput),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An ignore file that is a FIFO becomes this error's own variant, and
/// a failure of git converts as it does alone.
impl From<InputError> for WalkError {
    fn from(error: InputError) -> Self {
        match error {
            InputError::NotFile(irregular) => Self::Input(irregular),
            InputError::Git(error) => error.into(),
        }
    }
}

from_interruptible!(WalkError, RunChildError, Git);

/// The listing of a wiki's tree, each folder read once, and the fence that
/// git draws from it.
#[derive(Debug)]
pub struct Listing<'a> {
    /// The wiki's root, resolved.
    root: PathBuf,
    /// Where the wiki's exclude patterns are read from.
    patterns: PatternSource<'a>,
    /// How the run runs git.
    git: &'a Git,
    /// What each folder listed so far holds, by its path relative to the
    /// root, as bytes.
    folders: HashMap<Vec<u8>, Listed>,
    /// The paths the fence holds, once git is asked, which another listing
    /// of the same wiki may share.
    fence: Option<Arc<HashSet<Vec<u8>>>>,
    /// Whether the repository's ignore rules match the root and its index,
    /// once this listing has asked git for the fence.
    ignored: bool,
    /// Whether a question of this listing has asked the fence, drawn or not.
    fence_asked: bool,
    /// Whether a probe has warned about unavailable ignore rules this run.
    warned: bool,
}

/// Where a listing reads a wiki's exclude patterns from.
#[derive(Debug, Clone, Copy)]
pub enum PatternSource<'a> {
    /// The settings' exclude block, read and checked when an entry is first
    /// tested against it, as v1 reads it: a run that tests none reads
    /// none, and fails on none.
    Settings(&'a Settings),
    /// Patterns already read.
    Patterns(&'a Exclusions),
}

/// What the listing of one folder found.
#[derive(Debug)]
enum Listed {
    /// Its entries, in the order Python sorts their names.
    Entries(Arc<[Entry]>),
    /// Nothing: the folder is gone.
    Absent,
    /// The error of the listing.
    Failed(io::Error),
}

/// An index with a symlink, hard link or alternate spelling that could
/// name another file in the walk.
#[derive(Debug)]
struct Aliased {
    /// The index, relative to the root.
    path: PathBuf,
    /// The device of the file it is.
    device: u64,
    /// The inode of the file it is.
    inode: u64,
    /// Whether it is a symlink.
    link: bool,
}

/// Index ownership for callers that visit folders individually. A map may
/// reach only part of the tree, while a word count visits every folder.
#[derive(Debug, Default)]
pub(crate) struct IndexChecks {
    folders: Vec<RelativePath>,
    aliased: Vec<Aliased>,
}

impl IndexChecks {
    /// Lists one folder, keeping its path and any suspect index for the
    /// check across all the folders visited.
    pub(crate) fn visit(
        &mut self,
        listing: &mut Listing<'_>,
        folder: &RelativePath,
        context: Context<'_>,
    ) -> Run<Option<Folder>, WalkError> {
        let run = listing.list_folder(folder, context, &mut self.aliased);
        if matches!(run.result, Ok(Some(_))) {
            self.folders.push(folder.clone());
        }
        run
    }

    /// Checks the visited folders for a shared index. Only a possible
    /// alias needs the file names again, from the cached listings. The
    /// readers refuse symlinks themselves, even on a count cache hit.
    pub(crate) fn verify(
        &self,
        listing: &mut Listing<'_>,
        context: Context<'_>,
    ) -> Result<(), WalkError> {
        if self.aliased.iter().all(|index| index.link) {
            return Ok(());
        }
        let mut folders = Vec::with_capacity(self.folders.len());
        for folder in &self.folders {
            if let Some(found) = listing
                .list_folder(folder, context, &mut Vec::new())
                .result?
            {
                folders.push(found);
            }
        }
        listing.refuse_shared_index(&folders, &self.aliased)
    }
}

/// One entry of a folder, as the listing found it.
#[derive(Debug, Clone)]
struct Entry {
    /// Its name.
    name: OsString,
    /// What it is, its link not followed.
    kind: Kind,
}

/// What an entry is, as its folder's listing tells, a link not followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A folder.
    Folder,
    /// A regular file.
    File,
    /// A link.
    Link,
    /// Anything else, or what cannot be told.
    Other,
}

/// What the walk does with an entry it judges.
#[derive(Debug)]
enum Verdict {
    /// It keeps the entry, at this path.
    Keep(RelativePath),
    /// It takes the entry out, for this cause.
    Exclude(Cause),
}

impl<'a> Listing<'a> {
    /// Returns the listing of the wiki at `root`, a resolved path, under the
    /// exclude patterns `patterns` holds. Nothing is read yet.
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

    /// Returns the listing with `fence`, the fence an earlier listing of the
    /// same wiki drew, where there is one, so git is not asked again.
    pub(crate) fn with_fence(mut self, fence: Option<Arc<HashSet<Vec<u8>>>>) -> Self {
        self.fence = fence;
        self
    }

    /// Returns a listing of the same wiki that has listed no folder yet, for
    /// a pass that must find the tree as it stands by then, as v1 lists a
    /// folder again for each pass. The fence and what it says of the wiki
    /// are kept, since v1 asks git for them once a run.
    pub(crate) fn relisted(&self) -> Self {
        Self {
            root: self.root.clone(),
            patterns: self.patterns,
            git: self.git,
            folders: HashMap::new(),
            fence: self.fence.clone(),
            ignored: self.ignored,
            fence_asked: false,
            warned: self.warned,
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

    /// Returns how the run runs git.
    pub(crate) fn git(&self) -> &'a Git {
        self.git
    }

    /// Returns the fence, where git has been asked for it, for a later
    /// listing of the same wiki to share.
    pub(crate) fn drawn_fence(&self) -> Option<Arc<HashSet<Vec<u8>>>> {
        self.fence.clone()
    }

    /// Returns whether a question of this listing has asked the fence,
    /// whether it drew it or a listing it shares it with did.
    pub(crate) fn fence_asked(&self) -> bool {
        self.fence_asked
    }

    /// Walks the tree from the folder `scope`, as v1's `_walk` does: each
    /// folder the walk reaches, in pre-order, with the folders and files it
    /// keeps, and the entries it takes out.
    ///
    /// The fence and the patterns are asked about the paths `scope`
    /// prefixes, and the listing keeps each folder under its path. A folder
    /// that is gone before it is listed, the scope among them, is walked as
    /// absent, with every folder below it. A folder that can be listed but
    /// not searched is walked as empty, as v1 walks it. git is asked for the
    /// fence the first time an entry needs it, and a notice says where a
    /// repository encloses the root and git cannot tell what it ignores.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::NotUtf8`] for the first name in the walk's order
    /// that the wiki would manage and that is not UTF-8,
    /// [`WalkError::ListFolder`] for a folder the walk reaches that cannot be
    /// listed, [`WalkError::Git`] where git cannot be run,
    /// [`WalkError::Settings`] where the exclude block fails its check, and
    /// [`WalkError::Interrupted`] where `context` asks the run to stop. The
    /// notices emitted before the failure stay in the [`Run`].
    pub fn walk(&mut self, scope: &RelativePath, context: Context<'_>) -> Run<Tree, WalkError> {
        let mut notices = Vec::new();
        let result = self.classify(scope, context, &mut notices);
        Run { result, notices }
    }

    /// Refuses a wiki that the walk of the whole tree refuses for what it
    /// holds, for a write whose own walk covers one folder, since the
    /// refresh of the counts would make that walk only after the writes: a
    /// name that is not UTF-8 anywhere below the root, and an index
    /// that is no regular file, a link reaching no file, not a file of its
    /// own or a link. Returns the walk, which the refresh then takes, as v1's
    /// `_walk_root` returns it, or `None` where the walk fails otherwise.
    /// The walk is made on this listing, which reads only the folders it has
    /// not listed yet. Its other failures and its notices are dropped, so
    /// the run meets them where v1 does; a caller draws the fence first,
    /// where its notice must be said.
    ///
    /// A name made after a folder is listed is met only by the next walk of
    /// the whole wiki, which may come after the run has written.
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

    /// Returns the paths the fence holds, as v1's `_gitignore_fence` does,
    /// and asks git for them if no walk has.
    ///
    /// A path is relative to the root, as bytes. The fence holds what the
    /// repository that encloses the root ignores among the entries it
    /// probes, and nothing where no repository encloses it, where git cannot
    /// tell, or where the repository ignores the wiki itself.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::Git`] where git cannot be run and
    /// [`WalkError::Interrupted`] where `context` asks the run to stop.
    pub fn fence(&mut self, context: Context<'_>) -> Run<&HashSet<Vec<u8>>, WalkError> {
        let mut notices = Vec::new();
        let result = self.probed(context, &mut notices);
        Run { result, notices }
    }

    /// Returns whether the repository that encloses the root ignores the wiki
    /// itself, as v1's `_gitignored_wiki` does: its ignore rules match the
    /// root and its index. git is asked for the fence if no walk has, by the
    /// one probe that draws both, and the notice of a fence git cannot draw
    /// is pushed onto `notices`.
    ///
    /// A listing given the fence of another asks git nothing, and answers
    /// `false`: only the listing that draws the fence knows.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::Settings`] where the exclude block fails its check,
    /// [`WalkError::Git`] where git cannot be run and
    /// [`WalkError::Interrupted`] where `context` asks the run to stop.
    pub fn ignores_wiki(
        &mut self,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<bool, WalkError> {
        // Lint can ask about merge mappings before the first entry of the
        // walk loads the patterns that keep excluded trees out of the probe.
        self.exclusions()?;
        self.probed(context, notices)?;
        Ok(self.ignored)
    }

    /// Lists the folder `folder` below the root as v1's `_find_entries` does:
    /// the folders and files in it the walk keeps, each judged once, and
    /// whether it holds its index. `None` for a folder that is gone.
    ///
    /// The folder is read from the listing, so a folder a walk of this
    /// listing has reached is not read again. A folder that can be listed
    /// but not searched holds nothing, as in v1.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Listing::walk`] for the one folder. The
    /// notices emitted before the failure stay in the [`Run`].
    pub fn find_entries(
        &mut self,
        folder: &RelativePath,
        context: Context<'_>,
    ) -> Run<Option<Folder>, WalkError> {
        let mut aliased = Vec::new();
        let Run { result, notices } = self.list_folder(folder, context, &mut aliased);
        let result = result.and_then(|found| {
            if aliased.iter().any(|index| !index.link) {
                self.refuse_shared_index(found.as_slice(), &aliased)?;
            }
            Ok(found)
        });
        Run { result, notices }
    }

    /// Lists a folder and records any index to check against the other
    /// names reached by the caller.
    fn list_folder(
        &mut self,
        folder: &RelativePath,
        context: Context<'_>,
        aliased: &mut Vec<Aliased>,
    ) -> Run<Option<Folder>, WalkError> {
        let mut notices = Vec::new();
        let result = self.entries(
            folder.clone(),
            context,
            &mut notices,
            &mut Vec::new(),
            aliased,
        );
        Run { result, notices }
    }

    /// Walks the tree as [`Listing::walk`] does, and pushes each notice onto
    /// `notices` as it is emitted.
    fn classify(
        &mut self,
        scope: &RelativePath,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<Tree, WalkError> {
        let mut tree = Tree {
            folders: Vec::new(),
            excluded: Vec::new(),
        };
        let mut aliased = Vec::new();
        let mut stack = vec![scope.clone()];
        while let Some(folder) = stack.pop() {
            let Some(kept) =
                self.entries(folder, context, notices, &mut tree.excluded, &mut aliased)?
            else {
                continue;
            };
            stack.extend(kept.folders.iter().rev().cloned());
            tree.folders.push(kept);
        }
        if !aliased.is_empty() {
            self.refuse_shared_index(&tree.folders, &aliased)?;
        }
        Ok(tree)
    }

    /// Refuses an index that shares its file with another index or with
    /// a file the walk keeps, then any remaining symlink. Only a tree with
    /// a possible alias needs to ask the file system about individual pages.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::IndexNotOwn`] for a shared index, or
    /// [`WalkError::IndexLink`] for the first other symlink.
    fn refuse_shared_index(
        &self,
        folders: &[Folder],
        aliased: &[Aliased],
    ) -> Result<(), WalkError> {
        let mut indexes = HashMap::new();
        for index in aliased {
            let first = *indexes.entry((index.device, index.inode)).or_insert(index);
            if !index.link && !first.link && first.path != index.path {
                return Err(WalkError::IndexNotOwn {
                    index: first.path.clone(),
                    file: index.path.clone(),
                });
            }
        }
        for file in folders.iter().flat_map(|folder| &folder.files) {
            // A file gone since the walk listed it is no file the index is.
            let shared = fs::metadata(self.root.join(file.as_str()))
                .ok()
                .and_then(|metadata| indexes.get(&(metadata.dev(), metadata.ino())));
            if let Some(index) = shared {
                return Err(WalkError::IndexNotOwn {
                    index: index.path.clone(),
                    file: PathBuf::from(file.as_str()),
                });
            }
        }
        aliased
            .iter()
            .find(|index| index.link)
            .map_or(Ok(()), |index| {
                Err(WalkError::IndexLink {
                    path: index.path.clone(),
                })
            })
    }

    /// Lists the folder `folder` as [`Listing::find_entries`] does, pushes
    /// each notice onto `notices` as it is emitted, each entry the walk
    /// takes out onto `excluded`, in the order it meets them, and the index
    /// onto `aliased` where another name might reach it. An index that is
    /// neither a file nor a folder, or a link reaching no file, is refused
    /// before anything reads it.
    fn entries(
        &mut self,
        folder: RelativePath,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
        excluded: &mut Vec<Excluded>,
        aliased: &mut Vec<Aliased>,
    ) -> Result<Option<Folder>, WalkError> {
        context.check_interrupt()?;
        let listed = match self.list(folder.as_str().as_bytes()) {
            Listed::Entries(entries) => Ok(Arc::clone(entries)),
            Listed::Absent => return Ok(None),
            Listed::Failed(error) => Err(copied(error)),
        };
        let entries = listed.map_err(|error| WalkError::ListFolder {
            path: self.absolute(folder.as_str().as_bytes()),
            error,
        })?;
        // A folder we can read but cannot search looks empty to v1.
        // The index lookup checks search permission even without an index.
        let relative = joined(folder.as_str().as_bytes(), INDEX.as_bytes());
        let absolute = self.absolute(&relative);
        let metadata = fs::symlink_metadata(&absolute);
        let mut kept = Folder {
            path: folder,
            index: false,
            folders: Vec::new(),
            files: Vec::new(),
        };
        if metadata
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
        {
            return Ok(Some(kept));
        }
        for entry in entries.iter() {
            let relative = joined(kept.path.as_str().as_bytes(), entry.name.as_bytes());
            // A link is read as what it leads to, as v1's `is_dir` and
            // `is_file` read it, and an entry that is neither is no part
            // of the walk.
            let (is_folder, is_file) = match entry.kind {
                Kind::Folder => (true, false),
                Kind::File => (false, true),
                Kind::Other => (false, false),
                Kind::Link => fs::metadata(self.absolute(&relative))
                    .map_or((false, false), |metadata| {
                        (metadata.is_dir(), metadata.is_file())
                    }),
            };
            if !(is_folder || is_file) {
                continue;
            }
            let index = is_file && (entry.name.as_bytes() == INDEX.as_bytes());
            kept.index |= index;
            let verdict = if index {
                Verdict::Exclude(Cause::Index)
            } else {
                self.verdict(entry, &relative, context, notices)?
            };
            match verdict {
                Verdict::Exclude(cause) => excluded.push(Excluded {
                    path: PathBuf::from(OsString::from_vec(relative)),
                    cause,
                }),
                Verdict::Keep(kept_path) if is_folder => kept.folders.push(kept_path),
                Verdict::Keep(kept_path) => kept.files.push(kept_path),
            }
        }
        // The file system may find the index through a link or under
        // another spelling, even when the listing had no exact match.
        let link = metadata
            .as_ref()
            .is_ok_and(|metadata| metadata.is_symlink());
        let metadata = if link {
            fs::metadata(&absolute)
        } else {
            metadata
        };
        match metadata {
            Ok(metadata) => {
                if !(metadata.is_file() || metadata.is_dir()) {
                    return Err(WalkError::IndexNotFile {
                        path: PathBuf::from(OsString::from_vec(relative)),
                    });
                }
                if metadata.is_file() {
                    if link || metadata.nlink() > 1 || !kept.index {
                        aliased.push(Aliased {
                            path: PathBuf::from(OsString::from_vec(relative)),
                            device: metadata.dev(),
                            inode: metadata.ino(),
                            link,
                        });
                    }
                    kept.index = true;
                }
            }
            Err(error) if link && is_broken_link(&absolute, &error) => {
                return Err(WalkError::IndexBrokenLink {
                    path: PathBuf::from(OsString::from_vec(relative)),
                });
            }
            // Any other failure to reach the index is left to the reads.
            Err(_) => {}
        }
        Ok(Some(kept))
    }

    /// Judges `entry`, a folder or a file at `relative` that is no index, as
    /// v1's `_is_excluded_dir` and `_is_excluded_file` do: the walk takes it
    /// out, for its cause, or keeps it, as its path's text.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::NotUtf8`] where the walk would keep an entry
    /// whose path is not UTF-8, and the errors of the fence's probe.
    fn verdict(
        &mut self,
        entry: &Entry,
        relative: &[u8],
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<Verdict, WalkError> {
        if entry.name.as_bytes().starts_with(b".") {
            return Ok(Verdict::Exclude(Cause::Dot));
        }
        if entry.kind == Kind::Link {
            return Ok(Verdict::Exclude(Cause::Link));
        }
        // NOTE: A path that is not UTF-8 is matched by its folder alone,
        // which the walk keeps as text: a pattern that takes the folder out
        // takes the name with it, as v1's does. Where an earlier pattern
        // would match the name alone, v1 names that one, which shows only in
        // the probe's answer, never in a command's output.
        let decoded = str::from_utf8(relative);
        let exclusions = self.exclusions()?;
        let matched = match decoded {
            Ok(text) => exclusions.excluded_by(text),
            Err(_) => str::from_utf8(parent(relative))
                .ok()
                .and_then(|folder| exclusions.excluded_by(folder)),
        };
        if let Some(pattern) = matched {
            return Ok(Verdict::Exclude(Cause::Pattern(pattern.to_owned())));
        }
        if self.is_gitignored(relative, context, notices)? {
            return Ok(Verdict::Exclude(Cause::Gitignore));
        }
        match decoded {
            Ok(text) => Ok(Verdict::Keep(RelativePath::walked(text.to_owned()))),
            Err(error) => Err(WalkError::NotUtf8 {
                path: PathBuf::from(OsStr::from_bytes(relative)),
                at: error.valid_up_to(),
            }),
        }
    }

    /// Returns whether the walk reaches the folder `relative` below the root,
    /// as v1's `_is_indexed_dir` decides: whether no folder on its path, it
    /// included, is one the walk takes out. The fence's notices are pushed
    /// onto `notices`.
    ///
    /// The walk descends from the root, so a folder below one it takes out
    /// is never reached, whatever the folder itself is. `relative` is empty
    /// for the root itself.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::Settings`] where the exclude block fails its
    /// check, and the errors of the fence's probe.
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

    /// Returns whether the walk takes out the folder `relative` below the
    /// root, as v1's `_is_excluded_dir` decides: by a dot, a link, a pattern
    /// or the fence, in that order. The fence's notices are pushed onto
    /// `notices`.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::Settings`] where the exclude block fails its
    /// check, and the errors of the fence's probe.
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

    /// Returns the pattern, as written, that takes out `relative` or a
    /// folder above it below the root, as v1's `_excluded_by` does.
    ///
    /// A path that is not UTF-8 is tested by the nearest folder above it
    /// that is, as the walk tests such a name.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::Settings`] where the exclude block fails its
    /// check.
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

    /// Returns whether the fence holds `relative` or a folder above it below
    /// the root, as v1's `_is_gitignored` does, and pushes the notice of a
    /// fence git cannot draw onto `notices`.
    ///
    /// # Errors
    ///
    /// Returns the errors of the fence's probe.
    pub(crate) fn is_gitignored(
        &mut self,
        relative: &[u8],
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<bool, WalkError> {
        let fence = self.probed(context, notices)?;
        let mut candidate = relative;
        while !candidate.is_empty() {
            if fence.contains(candidate) {
                return Ok(true);
            }
            candidate = parent(candidate);
        }
        Ok(false)
    }

    /// Returns the paths the fence holds, as [`Listing::fence`] does, and
    /// pushes the notice of a fence git cannot draw onto `notices`.
    fn probed(
        &mut self,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<&HashSet<Vec<u8>>, WalkError> {
        self.fence_asked = true;
        if self.fence.is_none() {
            let payload = self.candidates_payload(context)?;
            let probe = git::gitignore_matches(self.git, &self.root, payload, context)?;
            if probe == IgnoreProbe::Unavailable && !self.warned {
                notices.push(Notice::GitFenceUnavailable);
                self.warned = true;
            }
            self.ignored = probe.ignores_wiki();
            self.fence = Some(Arc::new(probe.into_fence()));
        }
        let fence: &HashSet<Vec<u8>> = self.fence.get_or_insert_default();
        Ok(fence)
    }

    /// Builds the NUL-delimited `./<path>\0` stdin payload for every entry
    /// below the root with no name on its path that opens with a dot, a link
    /// to a folder included and nothing below it, as `os.walk` lists them for
    /// v1's `_gitignore_matches`. Git refuses the whole batch for a path
    /// beyond a symlinked folder. Skip unreadable folders and trees the
    /// walk excludes. A direct fence probe must not force settings validation.
    fn candidates_payload(&mut self, context: Context<'_>) -> Result<Vec<u8>, Interrupted> {
        let patterns = self.patterns;
        let mut payload = Vec::with_capacity(64 * 1024);
        // Probe the root and its index to distinguish an ignored wiki from
        // individual ignored paths within it.
        git::push_candidate(&mut payload, b"", b".");
        git::push_candidate(&mut payload, b"", INDEX.as_bytes());
        let mut stack = vec![Vec::new()];
        while let Some(folder) = stack.pop() {
            context.check_interrupt()?;
            let Listed::Entries(entries) = self.list(&folder) else {
                continue;
            };
            for entry in entries.iter() {
                let name = entry.name.as_bytes();
                if name.starts_with(b".") {
                    continue;
                }
                if entry.kind == Kind::Folder {
                    let child = joined(&folder, name);
                    if let PatternSource::Patterns(exclusions) = patterns
                        && let Ok(path) = str::from_utf8(&child)
                        && exclusions.excluded_by(path).is_some()
                    {
                        continue;
                    }
                    stack.push(child);
                }
                git::push_candidate(&mut payload, &folder, name);
            }
        }
        Ok(payload)
    }

    /// Returns the names in the folder `relative`, as `os.listdir` gives
    /// them, from the listing: none for a folder that is gone.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::ListFolder`] for a folder that cannot be listed.
    pub(crate) fn names(&mut self, relative: &[u8]) -> Result<Vec<OsString>, WalkError> {
        let path = self.absolute(relative);
        match self.list(relative) {
            Listed::Entries(entries) => {
                Ok(entries.iter().map(|entry| entry.name.clone()).collect())
            }
            Listed::Absent => Ok(Vec::new()),
            Listed::Failed(error) => Err(WalkError::ListFolder {
                path,
                error: copied(error),
            }),
        }
    }

    /// Returns what the folder `relative` holds, listing it the first time
    /// it is asked for.
    fn list(&mut self, relative: &[u8]) -> &Listed {
        if !self.folders.contains_key(relative) {
            let path = self.absolute(relative);
            let listed = match read(&path) {
                Ok(entries) => Listed::Entries(entries.into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Listed::Absent,
                Err(error) => Listed::Failed(error),
            };
            self.folders.insert(relative.to_vec(), listed);
        }
        &self.folders[relative]
    }

    /// Returns the wiki's exclude patterns, read from the settings the first
    /// time they are asked for.
    ///
    /// # Errors
    ///
    /// Returns [`WalkError::Settings`] where the exclude block fails its
    /// check.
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

    /// Returns the path of `relative` below the root: the root itself, with
    /// no separator after it, for the empty path, as Python joins it.
    fn absolute(&self, relative: &[u8]) -> PathBuf {
        if relative.is_empty() {
            return self.root.clone();
        }
        self.root.join(OsStr::from_bytes(relative))
    }
}

/// Returns a copy of `error`, an error of a listing the walk keeps, for the
/// error of one walk: its number, or its kind and text where it has none.
fn copied(error: &io::Error) -> io::Error {
    error.raw_os_error().map_or_else(
        || io::Error::new(error.kind(), error.to_string()),
        io::Error::from_raw_os_error,
    )
}

/// Returns the entries of the folder `path`, in the order Python sorts their
/// names: by the code points of each as `os.fsdecode` decodes it, a byte
/// that is not UTF-8 read as its surrogate.
fn read(path: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let kind = entry.file_type().map_or(Kind::Other, |kind| {
            if kind.is_symlink() {
                Kind::Link
            } else if kind.is_dir() {
                Kind::Folder
            } else if kind.is_file() {
                Kind::File
            } else {
                Kind::Other
            }
        });
        entries.push(Entry {
            name: entry.file_name(),
            kind,
        });
    }
    // NOTE: Python sorts the paths of one folder by their names alone, so
    // the name's code points are the key, never a path's bytes. For valid
    // UTF-8 names, raw byte order is identical to Unicode code-point order.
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

/// Returns whether `path`, whose `fs::metadata` failed with `error`, is a
/// link that reaches no file: its target is missing, it loops, or its path
/// runs through a file. A link the run may not follow is not one.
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
