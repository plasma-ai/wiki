//! The folders outside a wiki that its links may reach, `links.external`,
//! and the wikis there, as v1's `Wiki` reads them: the folder that holds a
//! target, the wiki that encloses one, the fix a link's issue names, and
//! the cause of a row's target that the walk takes out (`_external_folder`,
//! `_link_wiki` and the functions they call).
//!
//! A link means what its text says: a target is joined onto the root by its
//! text and never resolved, and only the questions put to the file system
//! follow a link on its path. A target inside the walked tree has no link on
//! its path, which the walk never follows, so it resolves to itself; only a
//! folder outside the tree is resolved, where v1 resolves one.
//!
//! A guest wiki is another root, with settings and a tree of its own, that
//! encloses an external target. It is judged once a run, by its own exclude
//! patterns and its own fence: its settings are read as the host's are,
//! without their warnings, and its hook is never loaded or refused, since
//! the engine judges it without resolving it as a command's wiki. Its fence's
//! notices are the host's, and a failure of its settings is the host's too,
//! behind a prefix that names it.
//!
//! The questions of a run may run on several threads, so a wiki's fence is a
//! [`SharedFence`], drawn once by the first question that needs it, and what
//! the questions notice is a [`Noticed`], which keeps each question that
//! asked a fence git could not draw: v1 notices such a fence once a run, at
//! the first question in its order that asks it. A fence is the host's or a
//! guest's, by the folder the guest was judged at ([`FenceOwner`]), so two
//! folders that lead to one root notice two fences, as v1's two wikis do.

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
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;

use wiki_pytext::codec;
use wiki_pytext::path;
use wiki_pytext::repr;

use crate::context::Context;
use crate::context::Interrupted;
use crate::git::Git;
use crate::name;
use crate::notice::Notice;
use crate::relative::RelativePath;
use crate::root::Exempt;
use crate::root::Places;
use crate::root::ResolveRootError;
use crate::settings::CheckSettingsError;
use crate::settings::LinkFolder;
use crate::settings::LinkReason;
use crate::settings::SETTINGS;
use crate::settings::Settings;
use crate::settings::WIKI_DIR;
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::PatternSource;
use crate::walk::WalkError;

/// The suffix of a page.
const PAGE_SUFFIX: &str = ".md";

/// Why the walk takes out the target of an index row that is still on
/// disk, in the order v1 asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipCause {
    /// The target is a link.
    Link,
    /// The exclude pattern, as written, that names the target or a folder
    /// above it.
    Pattern(String),
    /// The fence holds the target or a folder above it.
    Gitignore,
}

/// The failure of a question about an external target that needs the wiki
/// enclosing it.
#[derive(Debug, thiserror::Error)]
pub enum LinkWikiError {
    /// The settings of a guest wiki cannot be read or fail their check: the
    /// message the host's own would give, behind the guest's folder. v1
    /// raises it as a `ValueError`.
    #[error("links.external wiki {}: {failure}", repr::py_repr(.folder))]
    Settings {
        /// The guest's folder, relative to the host's root.
        folder: String,
        /// The failure, in v1's words for the host's own, which the message
        /// holds whole.
        failure: CheckSettingsError,
    },
    /// No home is found for the two folders that are never a wiki's root.
    #[error(transparent)]
    Home(ResolveRootError),
    /// The guest's fence cannot be drawn.
    #[error(transparent)]
    Walk(WalkError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WalkError> for LinkWikiError {
    fn from(error: WalkError) -> Self {
        match error {
            WalkError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Walk(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<ResolveRootError> for LinkWikiError {
    fn from(error: ResolveRootError) -> Self {
        match error {
            ResolveRootError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Home(error),
        }
    }
}

/// The link folders of a wiki for one run, with the wikis that enclose its
/// external targets, each judged once, as v1's `_link_wikis` holds them.
///
/// A folder is judged once a run however many targets reach it, and the
/// guest's settings, including a failed parse, are shared by every question
/// that follows.
#[derive(Debug)]
pub struct Links<'a> {
    /// The wiki's root, resolved.
    root: &'a Path,
    /// The wiki's link folders, as its settings give them.
    folders: &'a [LinkFolder],
    /// What the run reads of the user's homes.
    places: Places<'a>,
    /// The folders a zone's file is looked for in, for a guest's settings.
    tzpath: &'a [PathBuf],
    /// How the run runs git, for a guest's fence.
    git: &'a Git,
    /// The two folders that are never a wiki's root, once a folder that
    /// holds a control folder asks.
    exempt: OnceLock<Exempt>,
    /// The verdict on each folder judged so far: the guest rooted there, or
    /// `None` for a plain folder.
    judged: Mutex<HashMap<PathBuf, Option<Arc<Guest>>>>,
}

/// A wiki that encloses an external target, as v1's plain `Wiki` of its
/// root reads it.
#[derive(Debug)]
struct Guest {
    /// Its root, resolved.
    root: PathBuf,
    /// Its settings, checked outside the lock on the folder lookup.
    settings: Settings,
    /// Its fence, drawn by the first question that needs it.
    fence: SharedFence,
}

/// A wiki's fence for a run whose questions run on several threads: the
/// first question that needs it draws it, under the lock, so git is asked
/// once a run, and every later question reads it.
#[derive(Debug, Default)]
pub struct SharedFence {
    /// The wiki whose fence it is.
    owner: FenceOwner,
    /// The fence, once drawn.
    drawn: Mutex<Option<Drawn>>,
}

/// The wiki whose fence a question asks, as v1 holds one wiki for each: the
/// host, or the guest judged at a folder, spelled as the links reach it, so
/// two folders that lead to one root are two guests.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum FenceOwner {
    /// The wiki the run is of.
    #[default]
    Host,
    /// The guest judged at this folder, never resolved.
    Guest(PathBuf),
}

/// A fence drawn for a run.
#[derive(Debug, Clone)]
struct Drawn {
    /// The paths it holds.
    paths: Arc<HashSet<Vec<u8>>>,
    /// Whether a question drew it where git could not, so that its notice
    /// is owed where a question first asks it in the run's order.
    owed: bool,
}

/// What questions about links noticed, in the order they noticed it: their
/// notices, and each question that asked a fence git could not draw.
///
/// v1 notices such a fence once a run, where a question first asks it, and
/// the questions of a run may run on several threads in any order, so every
/// such question is kept, and [`Noticed::place`] keeps the first in the
/// run's order.
#[derive(Debug, Default)]
pub struct Noticed {
    /// What was noticed, in order.
    entries: Vec<Noted>,
}

/// One thing a question noticed.
#[derive(Debug)]
enum Noted {
    /// A notice.
    Notice(Notice),
    /// A question asked the fence of this wiki, which git could not draw.
    Unavailable(FenceOwner),
}

impl<'a> Links<'a> {
    /// Returns the link folders `folders` of the wiki at `root`, a resolved
    /// path, with `places` the homes the run reads, `tzpath` the search path
    /// of a guest's zone and `git` how the run runs git. Nothing is judged
    /// yet.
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
            exempt: OnceLock::new(),
            judged: Mutex::new(HashMap::new()),
        }
    }

    /// Returns the wiki's root, resolved.
    pub(crate) fn root(&self) -> &'a Path {
        self.root
    }

    /// Returns how the run runs git.
    pub(crate) fn git(&self) -> &'a Git {
        self.git
    }

    /// Returns the folder that holds `path`, a normalized absolute path, as
    /// v1's `_external_folder` does (see [`external_folder`]).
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
            && is_file(page)
    }

    /// Returns the target a link to the folder `joined` takes where the wiki
    /// that encloses it indexes it, as v1's `_external_index_target` does:
    /// the folder's index, spelled from the root, less its suffix. `None`
    /// where no wiki encloses the folder, the folder holds no index, or the
    /// enclosing wiki's walk never reaches it, by that wiki's own rules.
    ///
    /// `joined` is an external target joined onto the root, normalized and
    /// never resolved. The guest's fence is drawn where a folder on the path
    /// needs it, and what it notices is kept on `noticed`.
    ///
    /// # Errors
    ///
    /// Returns [`LinkWikiError::Settings`] where the enclosing wiki's settings
    /// cannot be read or fail their check, and the other errors of judging it
    /// and of its fence.
    pub fn external_index_target(
        &self,
        joined: &Path,
        context: Context<'_>,
        noticed: &mut Noticed,
    ) -> Result<Option<String>, LinkWikiError> {
        let Some((guest_root, guest)) = self.link_wiki(joined, context)? else {
            return Ok(None);
        };
        let index = joined.join(INDEX);
        if !is_file(&index) {
            return Ok(None);
        }
        // NOTE: The folder is read again from the guest's resolved root, the
        // base its questions contain against, while `joined` keeps the text
        // the link wrote. Its names are bytes: a guest above the root reads
        // names of the root's own path.
        let inner = name::relpath(&guest_root, joined).as_bytes();
        if !guest.is_indexed_dir(inner, self.git, context, noticed)? {
            return Ok(None);
        }
        let spelled = relpath(&index, self.root);
        Ok(Some(
            spelled
                .strip_suffix(PAGE_SUFFIX)
                .unwrap_or(&spelled)
                .to_owned(),
        ))
    }

    /// Returns the spelling from the root of the file, page or folder an
    /// external target `reading` names, as v1's `_external_spelling` does:
    /// the target where a page names it by its stem, the index of a folder
    /// the wiki enclosing it indexes, then the target where anything is
    /// there. `None` for a target inside the root, under no link folder of
    /// this machine, or that reaches nothing.
    ///
    /// `reading` is normalized and absolute. A guest whose settings fail
    /// gives no spelling, and the run goes on: only a link whose own verdict
    /// needs that wiki fails.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Links::external_index_target`] but
    /// [`LinkWikiError::Settings`].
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
        if !is_dir(&folder.joined) {
            return Ok(None);
        }
        // The ladder a link is read by: a page by its stem, a folder another
        // wiki indexes by its index, then the file or folder itself.
        let spelling = relpath(reading, self.root);
        if self.external_page(&suffixed(reading)) {
            return Ok(Some(spelling));
        }
        match self.external_index_target(reading, context, noticed) {
            Ok(Some(index_target)) => return Ok(Some(index_target)),
            Ok(None) => {}
            Err(LinkWikiError::Settings { .. }) => return Ok(None),
            Err(error) => return Err(error),
        }
        Ok(exists(reading).then_some(spelling))
    }

    /// Returns the wiki that encloses the external path `path`, as v1's
    /// `_link_wiki` finds it: the nearest folder on its path, from the
    /// deepest that exists up to the file system's root, that holds a
    /// wiki's settings file, with the guest rooted there.
    ///
    /// # Errors
    ///
    /// Returns the errors of judging a folder.
    fn link_wiki(
        &self,
        path: &Path,
        context: Context<'_>,
    ) -> Result<Option<(PathBuf, Arc<Guest>)>, LinkWikiError> {
        // NOTE: A target thousands of names long, an unclosed link that
        // swallows a page, is never spelled whole for each of its folders:
        // the deepest that exists is found from the root down.
        let (anchor, names) = name::parts(path.as_os_str().as_bytes());
        let mut deepest = PathBuf::from(OsStr::from_bytes(anchor));
        for part in names {
            let candidate = deepest.join(OsStr::from_bytes(part));
            if !is_dir(&candidate) {
                break;
            }
            deepest = candidate;
        }
        let mut judged = self
            .judged
            .lock()
            .expect("judged lock should not be poisoned");
        for folder in deepest.ancestors() {
            context.check_interrupt()?;
            let guest = match judged.get(folder) {
                Some(guest) => guest.clone(),
                None => {
                    let guest = self.judge(folder)?;
                    judged.insert(folder.to_path_buf(), guest.clone());
                    guest
                }
            };
            if let Some(guest) = guest {
                // Other workers can look up unrelated guests while this
                // guest's settings are read and checked once.
                drop(judged);
                guest
                    .settings
                    .exclude()
                    .map_err(|failure| LinkWikiError::Settings {
                        folder: relpath(folder, self.root),
                        failure,
                    })?;
                return Ok(Some((folder.to_path_buf(), guest)));
            }
        }
        Ok(None)
    }

    /// Returns the guest rooted at `folder`, or `None` for a plain folder.
    ///
    /// # Errors
    ///
    /// Returns [`LinkWikiError::Settings`] for an unreadable marker and
    /// [`LinkWikiError::Home`] where the user's home cannot be found.
    fn judge(&self, folder: &Path) -> Result<Option<Arc<Guest>>, LinkWikiError> {
        let marked = self
            .is_link_wiki_root(folder)
            .map_err(|error| match error {
                Marker::Unreadable(reason) => LinkWikiError::Settings {
                    folder: relpath(folder, self.root),
                    failure: CheckSettingsError::Unreadable(reason),
                },
                Marker::Home(error) => LinkWikiError::from(error),
            })?;
        if !marked {
            return Ok(None);
        }
        let root = resolved(folder);
        let settings = Settings::new(root.clone(), self.tzpath.to_vec());
        Ok(Some(Arc::new(Guest {
            root,
            settings,
            fence: SharedFence {
                owner: FenceOwner::Guest(folder.to_path_buf()),
                drawn: Mutex::default(),
            },
        })))
    }

    /// Returns whether `path` holds another wiki's settings file, as v1's
    /// `_is_link_wiki_root` decides: its control folder is there, it is
    /// neither the home directory nor the parent of the config home, where
    /// the user's config file has the settings file's name, and the
    /// settings file is a regular file.
    ///
    /// The control folder is asked about first, so the homes are read only
    /// for a folder that holds one.
    fn is_link_wiki_root(&self, path: &Path) -> Result<bool, Marker> {
        if !is_dir(&path.join(WIKI_DIR)) {
            return Ok(false);
        }
        let exempt = match self.exempt.get() {
            Some(exempt) => exempt,
            None => {
                let exempt = self.places.exempt().map_err(Marker::Home)?;
                self.exempt.get_or_init(|| exempt)
            }
        };
        if resolved(path) == exempt.home {
            return Ok(false);
        }
        if resolved(&path.join(WIKI_DIR)) == exempt.config_home {
            return Ok(false);
        }
        // A settings file that is not there makes a plain folder, and one
        // that cannot be asked about is the caller's to report.
        match fs::metadata(path.join(SETTINGS)) {
            Ok(metadata) => Ok(metadata.is_file()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(Marker::Unreadable(
                error
                    .raw_os_error()
                    .map_or_else(|| error.to_string(), codec::strerror),
            )),
        }
    }
}

/// Why a folder's settings file cannot be asked about.
#[derive(Debug)]
enum Marker {
    /// The file system cannot say what it is: why, in the platform's words.
    Unreadable(String),
    /// No home is found for the two folders that are never a wiki's root.
    Home(ResolveRootError),
}

impl Guest {
    /// Returns whether the guest's walk reaches the folder `relative` below
    /// its root, as v1's `_is_indexed_dir` of the guest decides, by its own
    /// exclude patterns and its own fence, which git is asked for once.
    fn is_indexed_dir(
        &self,
        relative: &[u8],
        git: &Git,
        context: Context<'_>,
        noticed: &mut Noticed,
    ) -> Result<bool, WalkError> {
        let patterns = PatternSource::Settings(&self.settings);
        self.fence
            .ask(&self.root, patterns, git, noticed, |listing, notices| {
                listing.is_indexed_dir(relative, context, notices)
            })
    }
}

impl SharedFence {
    /// Returns the host's fence, of the wiki `listing` is of, drawn where its
    /// walk drew it, whose notice the walk emitted, or for a question to
    /// draw.
    pub fn of(listing: &Listing<'_>) -> Self {
        let drawn = listing
            .drawn_fence()
            .map(|paths| Drawn { paths, owed: false });
        Self {
            owner: FenceOwner::Host,
            drawn: Mutex::new(drawn),
        }
    }

    /// Returns the answer of `question`, asked of a listing of the wiki at
    /// `root` under the exclude patterns `patterns` that shares this fence,
    /// and keeps on `noticed` that it asked the fence where git could not
    /// draw it.
    ///
    /// The lock is held while no fence is drawn, so the question that draws
    /// it is the only one that runs git; once it is drawn, questions run on
    /// their own. A question never waits on the engine's pool while it holds
    /// the lock.
    ///
    /// # Errors
    ///
    /// Returns the error of `question`.
    pub(crate) fn ask<T>(
        &self,
        root: &Path,
        patterns: PatternSource<'_>,
        git: &Git,
        noticed: &mut Noticed,
        question: impl FnOnce(&mut Listing<'_>, &mut Vec<Notice>) -> Result<T, WalkError>,
    ) -> Result<T, WalkError> {
        // NOTE: A question that waited on the pool while the fence is undrawn
        // could have its thread run another file's check, which would lock
        // the fence again and never return.
        let guard = self
            .drawn
            .lock()
            .expect("fence lock should not be poisoned");
        let seeded = guard.clone();
        let mut held = seeded.is_none().then_some(guard);
        let mut listing = Listing::new(root.to_path_buf(), patterns, git)
            .with_fence(seeded.as_ref().map(|drawn| drawn.paths.clone()));
        // NOTE: The question pushes no notice but its fence's, which is
        // placed where the run first asks the fence.
        let mut notices = Vec::new();
        let answer = question(&mut listing, &mut notices);
        let owed = match seeded {
            Some(drawn) => drawn.owed,
            None => {
                let owed = !notices.is_empty();
                if let (Some(guard), Some(paths)) = (held.as_mut(), listing.drawn_fence()) {
                    **guard = Some(Drawn { paths, owed });
                }
                owed
            }
        };
        if owed && listing.fence_asked() {
            noticed.entries.push(Noted::Unavailable(self.owner.clone()));
        }
        answer
    }
}

impl Noticed {
    /// Adds `notice` after what is noticed so far.
    pub fn push(&mut self, notice: Notice) {
        self.entries.push(Noted::Notice(notice));
    }

    /// Adds what `other` noticed after what is noticed so far.
    pub fn append(&mut self, other: Self) {
        self.entries.extend(other.entries);
    }

    /// Returns the notices in order, with `git_fence_unavailable` where a
    /// question first asked each fence git could not draw that `placed`
    /// does not hold, and adds those fences to `placed`.
    ///
    /// The caller places what the questions of each file noticed in the
    /// run's order of files, with one `placed` for the run.
    pub fn place(self, placed: &mut HashSet<FenceOwner>) -> Vec<Notice> {
        self.entries
            .into_iter()
            .filter_map(|noted| match noted {
                Noted::Notice(notice) => Some(notice),
                Noted::Unavailable(owner) => {
                    placed.insert(owner).then_some(Notice::GitFenceUnavailable)
                }
            })
            .collect()
    }
}

/// Returns `target`, a link's text, joined onto the folder `base` and
/// normalized as v1 joins a target, `os.path.normpath` of `pathlib`'s join:
/// an absolute target in place of the folder, each `..` taking out the
/// name before it, and never resolved.
pub fn joined(base: &Path, target: &str) -> PathBuf {
    let (anchor, names) = name::parts(target.as_bytes());
    let (anchor, mut kept) = if anchor.is_empty() {
        name::parts(base.as_os_str().as_bytes())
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

/// Returns the link folder that holds `path`, a normalized absolute path, as
/// v1's `_external_folder` does: of the folders that open its parts, the one
/// of the most parts, so a folder beside an absent one never answers for
/// its targets. The containment is by the text of the parts, as every link's
/// is.
pub fn external_folder<'f>(folders: &'f [LinkFolder], path: &Path) -> Option<&'f LinkFolder> {
    // NOTE: The folders are read last first, so the first of the most parts
    // wins, as Python's `max` keeps it.
    folders
        .iter()
        .rev()
        .filter(|folder| name::inside_root(&folder.joined, path))
        .max_by_key(|folder| folder.joined.components().count())
}

/// Refuses a link folder of the wiki at `root` that a link on its path
/// leads back into the root, as v1's `_refuse_aliased_link_folders` does:
/// the one check of the settings that follows a path in the checkout, so it
/// is `lint`'s and `init`'s, never the settings check's.
///
/// # Errors
///
/// Returns [`CheckSettingsError::LinkFolder`] for the first such folder.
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

/// Returns the note of each link folder that names no folder on this
/// machine, as v1's `_warn_missing_link_folders` emits them: once a run,
/// whatever links reach it.
pub fn missing_link_folders(folders: &[LinkFolder]) -> Vec<Notice> {
    folders
        .iter()
        .filter(|folder| !is_dir(&folder.joined))
        .map(|folder| Notice::LinkFolderMissing {
            folder: folder.folder.clone(),
        })
        .collect()
}

/// Returns the link folder that would admit `joined`, an external target of
/// the wiki at `root` that no link folder holds, spelled from the root, as
/// v1's `_outside_entry` words it: the target where a folder is there, else
/// the folder above it, or the folder above the file on its path that can
/// never become a folder. `None` where no entry could admit it: the
/// target's folder is the file system's root, its spelling holds a NUL or a
/// backslash, which the settings refuse, or it resolves inside the root.
pub fn outside_entry(root: &Path, joined: &Path) -> Option<String> {
    let holder = if is_dir(joined) {
        joined.to_path_buf()
    } else {
        let holder = parent(joined);
        // NOTE: The nearest folder on disk is found from the root down, as
        // `Links::link_wiki` finds its deepest.
        let (anchor, names) = name::parts(holder.as_os_str().as_bytes());
        let mut nearest = PathBuf::from(OsStr::from_bytes(anchor));
        for part in names {
            let candidate = nearest.join(OsStr::from_bytes(part));
            if !exists(&candidate) {
                break;
            }
            nearest = candidate;
        }
        if is_dir(&nearest) {
            holder.to_path_buf()
        } else {
            parent(&nearest).to_path_buf()
        }
    };
    if parent(&holder) == holder {
        return None;
    }
    let spelling = relpath(&holder, root);
    if spelling.contains(['\0', '\\']) {
        return None;
    }
    if name::inside_root(root, &resolved(&holder)) {
        return None;
    }
    Some(spelling)
}

/// Returns why the walk takes out the target `target` of an index row of
/// the wiki the listing is of, where it is still on disk, as v1 asks in
/// turn its `_is_symlink_skipped`, `_target_excluded_by` and
/// `_target_gitignored`: the first cause that holds, `None` where none does.
///
/// Each asks about the target as written and with `.md` added, as a row
/// spells a page, each joined onto the root by its text, never resolved,
/// and passes over one that leaves the root. The fence's notices are pushed
/// onto `notices`.
///
/// # Errors
///
/// Returns [`WalkError::Settings`] where the exclude block fails its check,
/// and the errors of the fence's probe.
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
        // A symlink wins even where its destination is missing. A single
        // probe also tells which names remain for the policy checks.
        let Ok(metadata) = fs::symlink_metadata(&probe) else {
            continue;
        };
        if metadata.is_symlink() {
            return Ok(Some(SkipCause::Link));
        }
        probes.push(probe);
    }
    for probe in &probes {
        let relative = name::relpath(&root, probe).as_bytes();
        if let Some(pattern) = listing.excluded_by(relative)? {
            return Ok(Some(SkipCause::Pattern(pattern.to_owned())));
        }
    }
    for probe in &probes {
        let relative = name::relpath(&root, probe).as_bytes();
        if listing.is_gitignored(relative, context, notices)? {
            return Ok(Some(SkipCause::Gitignore));
        }
    }
    Ok(None)
}

/// Returns the target from the root that a link to `resolved`, a
/// normalized path inside the root of the wiki the listing is of, takes, as
/// v1's `_root_relative_form` does: the index for the root, the page by its
/// stem, the index of a folder the walk reaches, then any other folder or
/// file as it is. `None` where nothing is there.
///
/// # Errors
///
/// Returns the errors of [`Listing::is_indexed_dir`].
pub fn root_relative_form(
    listing: &mut Listing<'_>,
    resolved: &Path,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Option<String>, WalkError> {
    // NOTE: The root is linked by its index even before `update` makes one:
    // its bare form is the relative link's issue, and its stem would name a
    // file beside the wiki.
    if resolved.as_os_str() == listing.root().as_os_str() {
        return Ok(Some(
            INDEX.strip_suffix(PAGE_SUFFIX).unwrap_or(INDEX).to_owned(),
        ));
    }
    let relative = text(name::relpath(listing.root(), resolved)).to_owned();
    if is_file(&suffixed(resolved)) {
        return Ok(Some(relative));
    }
    if is_dir(resolved) && listing.is_indexed_dir(relative.as_bytes(), context, notices)? {
        let stem = INDEX.strip_suffix(PAGE_SUFFIX).unwrap_or(INDEX);
        return Ok(Some(format!("{relative}/{stem}")));
    }
    Ok(exists(resolved).then_some(relative))
}

/// Returns the target from the root that `target`, read from the folder of
/// the page `page`, takes, as v1's `_canonical_link_target` does: the form
/// [`root_relative_form`] gives where the target lands inside the root,
/// `None` where it leaves it.
///
/// # Errors
///
/// Returns the errors of [`root_relative_form`].
pub fn canonical_link_target(
    listing: &mut Listing<'_>,
    page: &RelativePath,
    target: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Option<String>, WalkError> {
    let root = listing.root().to_path_buf();
    let path = if page.is_root() {
        root.clone()
    } else {
        root.join(page.as_str())
    };
    let resolved = joined(parent(&path), target);
    if !name::inside_root(&root, &resolved) {
        return Ok(None);
    }
    root_relative_form(listing, &resolved, context, notices)
}

/// Returns `path` spelled from the folder `start`, both normalized and
/// absolute, as `os.path.relpath` spells it, by their names alone.
///
/// The names it holds past the two paths' shared ones come from a link's
/// text, never from a root's, so the spelling is text.
///
/// # Panics
///
/// Panics where those names are not UTF-8.
pub fn relpath(path: &Path, start: &Path) -> String {
    let names = |path: &'_ Path| -> Vec<Vec<u8>> {
        path.as_os_str()
            .as_bytes()
            .split(|&byte| byte == b'/')
            .filter(|name| !name.is_empty())
            .map(<[u8]>::to_vec)
            .collect()
    };
    let path = names(path);
    let start = names(start);
    let shared = path
        .iter()
        .zip(&start)
        .take_while(|(theirs, ours)| theirs == ours)
        .count();
    let mut spelled: Vec<Vec<u8>> = vec![b"..".to_vec(); start.len() - shared];
    spelled.extend(path[shared..].iter().cloned());
    if spelled.is_empty() {
        return ".".to_owned();
    }
    text(OsStr::from_bytes(&spelled.join(&b'/'))).to_owned()
}

/// Returns `path`, the spelling of a path past a root, as text.
///
/// # Panics
///
/// Panics if `path` is not UTF-8: its names come from a link's text or a
/// page's walked path.
fn text(path: &OsStr) -> &str {
    path.to_str()
        .expect("a path spelled past a root should be a link's text")
}

/// Returns the folder `path`, a normalized path, is in, as `pathlib`'s
/// `parent` gives it: the anchor for the anchor itself.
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

/// Returns `path`, a normalized path, with `.md` added to its last name, as
/// v1 spells the page of a target.
fn suffixed(path: &Path) -> PathBuf {
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.extend_from_slice(PAGE_SUFFIX.as_bytes());
    PathBuf::from(OsString::from_vec(bytes))
}

/// Returns `path`, an absolute path that holds no NUL, with every link on it
/// resolved, as `os.path.realpath` does.
fn resolved(path: &Path) -> PathBuf {
    path::realpath(path, Path::new("/"))
        .expect("a path the file system was asked about should hold no NUL")
}

/// Returns whether anything is at `path`, a link to it followed, as
/// `os.path.exists` asks.
fn exists(path: &Path) -> bool {
    fs::metadata(path).is_ok()
}

/// Returns whether `path` is a folder, a link to one followed, as
/// `os.path.isdir` asks.
fn is_dir(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// Returns whether `path` is a regular file, a link to one followed, as
/// `os.path.isfile` asks.
fn is_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}
