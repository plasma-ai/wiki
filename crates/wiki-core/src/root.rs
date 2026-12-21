//! The root of the wiki a command runs on, found from a path or from the
//! working folder, as v1's command line finds it (`resolve_wiki` and the
//! functions it calls in `wiki/cli/utils.py`).
//!
//! A folder is a wiki's root when it declares itself, with a
//! `.wiki/settings.json`, or when it tops a chain of indexed folders, each
//! with an `_index.md`. The resolution climbs from a path inside a wiki to
//! the wiki's root, and refuses a root that would take in another wiki. It
//! reports what it tolerated as notices, which the command line prints as
//! they come and `lint --json` reports, and it refuses a wiki with a hook,
//! which this engine never runs. The home directory and the config home's
//! parent are never a root: the user's config file there has a root's
//! marker's name.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::codec;
use wiki_pytext::path;
use wiki_pytext::path::RealpathError;

use crate::context::Context;
use crate::context::Interrupted;
use crate::notice::Notice;
use crate::run::Run;
use crate::settings::SETTINGS;
use crate::settings::WIKI_DIR;
use crate::walk::INDEX;

/// The folder a project's wiki is looked for in, below the working folder.
const DEFAULT_WIKI_NAME: &str = "wiki";

/// The hook file v1 loads a wiki's engine class from.
const HOOK: &str = ".wiki/wiki.py";

/// What the resolution reads from the run besides the path it is given:
/// the working folder and the user's homes.
#[derive(Debug, Clone, Copy)]
pub struct Places<'a> {
    /// The working folder, or the error of its read: Python reads it only
    /// where a resolution needs it.
    pub cwd: Result<&'a Path, &'a io::Error>,
    /// The home directory, as Python's `expanduser` reads `~`: `HOME`, or
    /// the user's entry in the user database where `HOME` is not set.
    pub home: Option<&'a Path>,
}

/// What the resolution does with a path inside a wiki, below its root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inside {
    /// It resolves to the wiki's root, with a notice.
    Resolve,
    /// It is refused, for a command whose argument names a file to write,
    /// which a root other than the path would put elsewhere.
    Refuse,
}

/// The failure of [`resolve_wiki_root`] and [`enclosing_wiki_root`].
///
/// Each message is the text of the exception v1 raises, in v1's words or in
/// Python's.
#[derive(Debug, thiserror::Error)]
pub enum ResolveRootError {
    /// Two folders of one path declare a wiki's root.
    #[error(
        "Ambiguous wiki root: {} is nested inside the wiki at {} (two .wiki/settings.json markers on one path).",
        path::diagnostic(.nearest),
        path::diagnostic(.farthest)
    )]
    Ambiguous {
        /// The declared root nearest the path.
        nearest: PathBuf,
        /// The declared root farthest from it.
        farthest: PathBuf,
    },
    /// No wiki is found from the working folder.
    #[error(
        "Could not locate .wiki/settings.json, _index.md, or wiki/_index.md from the current directory."
    )]
    NotFound,
    /// The working folder cannot be read, as Python's `OSError` of
    /// `os.getcwd()` words it.
    #[error("{text}")]
    Cwd {
        /// Python's text for the error.
        text: String,
    },
    /// A home is needed and none is found: neither `HOME` nor the user
    /// database names the user's own, or a path names another user's home,
    /// which the engine does not look up. The text is that of the
    /// `RuntimeError` `pathlib` raises where it finds none.
    #[error("Could not determine home directory.")]
    NoHome,
    /// A path holds a NUL.
    #[error(transparent)]
    Realpath(#[from] RealpathError),
    /// The run was asked to stop during a walk below a folder.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// The failure of [`resolve_wiki`].
///
/// The messages follow v1's exceptions where both versions refuse a wiki.
#[derive(Debug, thiserror::Error)]
pub enum ResolveWikiError {
    /// The root cannot be found.
    #[error(transparent)]
    Root(ResolveRootError),
    /// The path is inside a wiki, and [`Inside::Refuse`] refuses it.
    #[error(
        "Path is inside the wiki at: {}; pass --path {} and the root-relative name.",
        path::diagnostic(.enclosing),
        path::diagnostic(.enclosing)
    )]
    Inside {
        /// The root of the wiki the path is inside.
        enclosing: PathBuf,
    },
    /// The folder is neither declared nor indexed.
    #[error(
        "No wiki at: {} (missing .wiki/settings.json and _index.md).",
        path::diagnostic(.root)
    )]
    NoWiki {
        /// The folder.
        root: PathBuf,
    },
    /// The folder or its settings belong to the user's global configuration.
    #[error(
        "No wiki at: {} (reserved for the user's wiki configuration).",
        path::diagnostic(.root)
    )]
    Reserved {
        /// The folder.
        root: PathBuf,
    },
    /// The path names a file inside a wiki.
    #[error("No wiki at: {} (not a directory).", path::diagnostic(.root))]
    NotFolder {
        /// The path.
        root: PathBuf,
    },
    /// The folder is not declared, and a folder below it is.
    #[error(
        "Path encloses the wiki at: {}; run the command from that declared root.",
        path::diagnostic(.nested)
    )]
    Encloses {
        /// The declared root below the folder.
        nested: PathBuf,
    },
    /// The folder is not declared, and an indexed folder below it is
    /// reached only through one that is not indexed.
    #[error(
        "Path encloses the wiki at: {}, islanded from this tree by an unindexed folder; run the command with --path {}, or index the folder between them to make it part of this wiki.",
        path::diagnostic(.island),
        path::diagnostic(.island)
    )]
    Islands {
        /// The indexed folder.
        island: PathBuf,
    },
    /// A folder below the root cannot be listed, as Python's `OSError` of
    /// the listing words it, with the folder.
    #[error("{text}")]
    ListFolder {
        /// Python's text for the error.
        text: String,
    },
    /// The wiki has a hook, which this engine never runs.
    #[error("the wiki has a hook, {path:?}, and this version of wiki runs no hook")]
    Hook {
        /// The hook file.
        path: PathBuf,
    },
    /// The run was asked to stop during a walk below a folder.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<ResolveRootError> for ResolveWikiError {
    fn from(error: ResolveRootError) -> Self {
        match error {
            ResolveRootError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Root(error),
        }
    }
}

/// The two folders that are never a wiki's root, resolved.
#[derive(Debug)]
pub(crate) struct Exempt {
    /// The home directory.
    pub(crate) home: PathBuf,
    /// The user's config home, whose parent is exempt.
    pub(crate) config_home: PathBuf,
}

/// The wiki a command runs on, with the path discovery chose.
#[derive(Debug, PartialEq, Eq)]
pub struct ResolvedWiki {
    /// The wiki's root, resolved.
    pub root: PathBuf,
    /// The path returned by [`resolve_wiki_root`], before resolving a
    /// fallback's links or climbing to an enclosing root.
    pub selected: PathBuf,
}

/// Resolves the root of the wiki a command runs on, from `path` or from the
/// working folder, as v1's `resolve_wiki` does.
///
/// A path inside a wiki resolves to the wiki's root, with a notice, or is
/// refused, as `inside` says; a path that is a declared root names its own
/// wiki, even inside another. An undeclared root is refused where it would
/// take in a declared wiki or an indexed one below a folder that is not, and
/// a notice names each of the root's settings file and index that is
/// missing, and an index above a declared root. `fallbacks` are the roots a
/// caller nominates, in order (see [`resolve_wiki_root`]). A wiki with a
/// hook is refused once it is resolved, after its notices; a wiki that
/// another names in `links.external` is never resolved here, so its hook is
/// never refused.
///
/// The root is returned resolved, as v1's engine resolves it.
///
/// # Errors
///
/// Returns [`ResolveWikiError`] where no wiki's root is found, the path or
/// the root is refused, the wiki has a hook, or `context` asks the run to
/// stop during a walk below a folder. The notices emitted before the
/// failure stay in the [`Run`].
pub fn resolve_wiki(
    path: Option<&Path>,
    fallbacks: &[PathBuf],
    inside: Inside,
    places: &Places<'_>,
    context: Context<'_>,
) -> Run<ResolvedWiki, ResolveWikiError> {
    let mut notices = Vec::new();
    let result = resolve(path, fallbacks, inside, places, context, &mut notices);
    Run { result, notices }
}

/// Resolves a wiki's root directory, as v1's `resolve_wiki_root` does.
///
/// A `path` that is given resolves as it is given. Otherwise the root is the
/// folder of the working folder's ancestors, itself included, that declares
/// itself. An undeclared tree falls back to the top of the chain of indexed
/// folders above the nearest indexed ancestor, the working folder included,
/// unless the working folder is not indexed and holds an indexed folder of
/// its own; then to each root of `fallbacks` that is declared or indexed, in
/// order, and to the folder `wiki` of the working folder.
///
/// # Errors
///
/// Returns [`ResolveRootError::Ambiguous`] where two ancestors of the
/// working folder declare a root, [`ResolveRootError::NotFound`] where no
/// root is found from it, and [`ResolveRootError::Interrupted`] where
/// `context` asks the run to stop during the walk below it.
pub fn resolve_wiki_root(
    path: Option<&Path>,
    fallbacks: &[PathBuf],
    places: &Places<'_>,
    context: Context<'_>,
) -> Result<PathBuf, ResolveRootError> {
    // An explicit path resolves as it is given.
    if let Some(path) = path.filter(|path| !path.as_os_str().is_empty()) {
        let expanded = places.expanduser(path)?;
        return places.realpath(&expanded);
    }
    // The declared root wins. The whole chain is read, so a root nested in
    // another is refused.
    let cwd = places.realpath(places.cwd()?)?;
    let exempt = places.exempt()?;
    if let Some(root) = places.wiki_roots(cwd.ancestors(), &exempt)? {
        return Ok(root);
    }
    // An undeclared tree climbs from its nearest indexed ancestor, unless the
    // working folder is a project that holds a wiki of its own.
    // Only search the project for an indexed descendant if there is an
    // ancestor to climb to.
    context.check_interrupt()?;
    if let Some(climb_from) = cwd.ancestors().find(|folder| folder.join(INDEX).is_file())
        && (climb_from == cwd.as_path() || indexed_dir_below(&cwd, context)?.is_none())
    {
        return Ok(topmost(climb_from));
    }
    // A nomination, and then the project's own wiki, wins only where it is
    // declared or at least indexed.
    for candidate in fallbacks {
        if places.is_wiki_root(candidate, &exempt)? || candidate.join(INDEX).is_file() {
            return Ok(candidate.clone());
        }
    }
    let wiki_dir = cwd.join(DEFAULT_WIKI_NAME);
    if places.is_wiki_root(&wiki_dir, &exempt)? || wiki_dir.join(INDEX).is_file() {
        return Ok(wiki_dir);
    }
    Err(ResolveRootError::NotFound)
}

/// Returns the declared wiki root strictly above `path`, if any, as v1's
/// `enclosing_wiki_root` does: `path` itself is not read.
///
/// # Errors
///
/// Returns [`ResolveRootError::Ambiguous`] where two ancestors declare a
/// root.
pub fn enclosing_wiki_root(
    path: &Path,
    places: &Places<'_>,
) -> Result<Option<PathBuf>, ResolveRootError> {
    let exempt = places.exempt()?;
    places.wiki_roots(path.ancestors().skip(1), &exempt)
}

/// Returns each path a command names the wiki by, absolute, as
/// v1's `named_paths` does: a command that writes in the wiki checks each
/// symlink on them before its first write
/// ([`tracked::refuse_linked_wiki`](crate::tracked::refuse_linked_wiki)). A
/// `path` that is given names the wiki, read from the working folder where it
/// is relative. With none, check the fallback only if it was `selected` by
/// discovery. An unused link can lead to the same root as a climb from
/// the working folder. Wherever the working folder is read, `logical`, the
/// path the shell reached it by, counts too, since the process sees only the
/// folder a link on that path leads to.
///
/// # Errors
///
/// Returns [`ResolveRootError::NoHome`] where `path` opens with a `~` and no
/// home is found, [`ResolveRootError::Cwd`] where the working folder cannot
/// be read.
pub fn named_paths(
    path: Option<&Path>,
    selected: &Path,
    places: &Places<'_>,
    logical: Option<&Path>,
) -> Result<Vec<PathBuf>, ResolveRootError> {
    let mut named = Vec::new();
    if let Some(path) = path.filter(|path| !path.as_os_str().is_empty()) {
        let given = places.expanduser(path)?;
        if given.is_absolute() {
            return Ok(vec![given]);
        }
        named.push(places.cwd()?.join(given));
    } else {
        let cwd = places.cwd()?;
        if !cwd.starts_with(selected) {
            named.push(cwd.join(selected));
        }
    }
    if let Some(logical) = logical {
        named.insert(0, logical.to_path_buf());
    }
    Ok(named)
}

/// The refusal of [`refuse_nested_init`].
#[derive(Debug, thiserror::Error)]
pub enum RefuseInitError {
    /// The path is the home directory, whose settings file is the user's
    /// own config file.
    #[error(
        "Cannot initialize a wiki at the home directory: {} ({SETTINGS} there is the user-global trust store).",
        path::diagnostic(.path)
    )]
    Home {
        /// The path, as given.
        path: PathBuf,
    },
    /// The wiki would share the user's global configuration.
    #[error(
        "Cannot initialize a wiki at {} (reserved for the user's wiki configuration).",
        path::diagnostic(.path)
    )]
    Config {
        /// The path, as given.
        path: PathBuf,
    },
    /// The path is inside a wiki.
    #[error(
        "Cannot initialize inside the wiki at: {} (nested wikis are not supported).",
        path::diagnostic(.enclosing)
    )]
    Inside {
        /// The root of the wiki the path is inside.
        enclosing: PathBuf,
    },
    /// The home directory cannot be found, a path holds a NUL, or two
    /// ancestors of the path declare a root.
    #[error(transparent)]
    Root(#[from] ResolveRootError),
}

/// Refuses to make a wiki at `path` where it would share the user's home
/// directory or global settings. A declared ancestor also rules out a new
/// wiki, as does an indexed ancestor unless the path declares its own root.
/// A wiki has no boundary inside another, whose update would take in its pages.
///
/// # Errors
///
/// Returns the refusal, each described at [`RefuseInitError`].
pub fn refuse_nested_init(path: &Path, places: &Places<'_>) -> Result<(), RefuseInitError> {
    let exempt = places.exempt()?;
    let root = places.realpath(path)?;
    if same_folder(&root, &exempt.home) {
        return Err(RefuseInitError::Home {
            path: path.to_path_buf(),
        });
    }
    if places.uses_config_home(&root, &exempt)? {
        return Err(RefuseInitError::Config {
            path: path.to_path_buf(),
        });
    }
    let mut enclosing = places.wiki_roots(path.ancestors().skip(1), &exempt)?;
    if enclosing.is_none() && !path.join(SETTINGS).is_file() {
        enclosing = path
            .ancestors()
            .skip(1)
            .find(|ancestor| ancestor.join(INDEX).is_file())
            .map(topmost);
    }
    match enclosing {
        Some(enclosing) => Err(RefuseInitError::Inside { enclosing }),
        None => Ok(()),
    }
}

/// Resolves the root as [`resolve_wiki`] does, and pushes each notice onto
/// `notices` as it is emitted.
fn resolve(
    path: Option<&Path>,
    fallbacks: &[PathBuf],
    inside: Inside,
    places: &Places<'_>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<ResolvedWiki, ResolveWikiError> {
    let selected = resolve_wiki_root(path, fallbacks, places, context)?;
    // A fallback can be a link into a wiki. Its target has the ancestors
    // that matter for discovery. Keep the link itself for the write check.
    let expanded = places.expanduser(&selected)?;
    let mut wiki_root = places.realpath(&expanded)?;
    let exempt = places.exempt()?;
    // Refuse a reserved path before an enclosing wiki can claim it.
    if places.is_exempt(&wiki_root, &exempt)? {
        return Err(ResolveWikiError::Reserved { root: wiki_root });
    }
    // A path inside a declared wiki resolves to that wiki's root; one that
    // is a declared root itself names its own wiki.
    let (declared, enclosing) = if wiki_root.join(SETTINGS).is_file() {
        (true, None)
    } else if let Some(root) = places.wiki_roots(wiki_root.ancestors().skip(1), &exempt)? {
        (true, Some(root))
    } else {
        // An undeclared wiki leaves no marker, so an indexed path climbs its
        // chain of indexed parents, and a path that is not indexed belongs to
        // the chain of its nearest indexed ancestor.
        let chain = if wiki_root.join(INDEX).is_file() {
            Some(parent(&wiki_root)).filter(|chain| chain.join(INDEX).is_file())
        } else {
            wiki_root
                .ancestors()
                .skip(1)
                .find(|ancestor| ancestor.join(INDEX).is_file())
        };
        (false, chain.map(topmost))
    };
    if let Some(enclosing) = enclosing {
        if inside == Inside::Refuse {
            return Err(ResolveWikiError::Inside { enclosing });
        }
        // A repeated project-relative path like `--path docs` from inside
        // docs can be absent. A file cannot stand for the enclosing wiki.
        if fs::metadata(&wiki_root).is_ok_and(|entry| !entry.is_dir()) {
            return Err(ResolveWikiError::NotFolder { root: wiki_root });
        }
        // An index chain can also lead to a reserved folder.
        if !declared && places.is_exempt(&enclosing, &exempt)? {
            return Err(ResolveWikiError::Reserved { root: enclosing });
        }
        notices.push(inside_notice(&wiki_root, &enclosing));
        wiki_root = enclosing;
    }
    // A root is declared, or at least indexed.
    let has_index = wiki_root.join(INDEX).is_file();
    if !(declared || has_index) {
        return Err(ResolveWikiError::NoWiki { root: wiki_root });
    }
    // An undeclared root takes in no declared wiki, and no indexed one that
    // a folder that is not indexed cuts off from it.
    if !declared {
        if let Some(nested) = places.nested_wiki_root(&wiki_root, &exempt, context)? {
            return Err(ResolveWikiError::Encloses { nested });
        }
        if let Some(island) = island_wiki_root(&wiki_root, context)? {
            return Err(ResolveWikiError::Islands { island });
        }
    }
    // Name what the resolution tolerated. Only a settings file that is not
    // there at all is missing: whatever else stands there, the settings
    // read names it.
    if !declared {
        if let Err(error) = fs::metadata(wiki_root.join(SETTINGS))
            && error.kind() == io::ErrorKind::NotFound
        {
            notices.push(resolver_notice(|show| format!(
                "{}: .wiki/settings.json missing; restore it from git, or run `wiki update` to recreate it with default settings",
                show(&wiki_root)
            )));
        }
    } else if !has_index {
        notices.push(resolver_notice(|show| format!(
            "{}: wiki root is missing its _index.md; restore it from git or run `wiki update` to rebuild it",
            show(&wiki_root)
        )));
    }
    let above = parent(&wiki_root).join(INDEX);
    if declared && above.is_file() {
        notices.push(resolver_notice(|show| format!(
            "{} extends above the wiki root at {} (a foreign or damaged outer index; the root is declared by .wiki/settings.json)",
            show(&above),
            show(&wiki_root)
        )));
    }
    refuse_hook(&wiki_root)?;
    Ok(ResolvedWiki {
        root: wiki_root,
        selected,
    })
}

/// Refuses a wiki whose hook this engine cannot run.
///
/// # Errors
///
/// Returns [`ResolveWikiError::Hook`] when the hook exists at `root`.
pub fn refuse_hook(root: &Path) -> Result<(), ResolveWikiError> {
    let hook = root.join(HOOK);
    if hook.exists() {
        return Err(ResolveWikiError::Hook { path: hook });
    }
    Ok(())
}

impl Places<'_> {
    /// Returns the working folder.
    fn cwd(&self) -> Result<&Path, ResolveRootError> {
        self.cwd.map_err(|error| ResolveRootError::Cwd {
            text: codec::os_error_text(error),
        })
    }

    /// Returns `path` with every link resolved, as `os.path.realpath` does,
    /// reading a relative path from the working folder.
    fn realpath(&self, path: &Path) -> Result<PathBuf, ResolveRootError> {
        let cwd = if path.is_absolute() {
            Path::new("/")
        } else {
            self.cwd()?
        };
        Ok(path::realpath(path, cwd)?)
    }

    /// Returns the home directory as Python's `os.path.expanduser` reads
    /// `~`: `HOME` with no separator at its end, or `/` where nothing else is
    /// left.
    fn home(&self) -> Result<PathBuf, ResolveRootError> {
        let home = self.home.ok_or(ResolveRootError::NoHome)?;
        let bytes = home.as_os_str().as_bytes();
        let end = bytes
            .iter()
            .rposition(|&byte| byte != b'/')
            .map_or(0, |last| last + 1);
        Ok(if end == 0 {
            PathBuf::from("/")
        } else {
            PathBuf::from(OsStr::from_bytes(&bytes[..end]))
        })
    }

    /// Returns `path` with a `~` that opens it replaced by the home
    /// directory, as `pathlib`'s `expanduser` does: its first part, once
    /// the empty parts and the `.` parts are dropped, is read.
    fn expanduser(&self, path: &Path) -> Result<PathBuf, ResolveRootError> {
        let bytes = path.as_os_str().as_bytes();
        let mut parts = bytes
            .split(|&byte| byte == b'/')
            .filter(|part| !part.is_empty() && (*part != b"."));
        let first = parts.next().unwrap_or_default();
        if bytes.starts_with(b"/") || !first.starts_with(b"~") {
            return Ok(path.to_path_buf());
        }
        // NOTE: `~name` is another user's home, which Python reads from the
        // user database and this engine does not.
        if first != b"~" {
            return Err(ResolveRootError::NoHome);
        }
        let mut expanded = self.home()?;
        if expanded.as_os_str().as_bytes().starts_with(b"~") {
            return Err(ResolveRootError::NoHome);
        }
        for part in parts {
            expanded.push(OsStr::from_bytes(part));
        }
        Ok(expanded)
    }

    /// Returns the two folders that are never a wiki's root, resolved: the
    /// home directory, as `pathlib`'s `Path.home()` gives it, and the
    /// config home, `.wiki` in the home directory.
    pub(crate) fn exempt(&self) -> Result<Exempt, ResolveRootError> {
        let home = self.home()?;
        if home.as_os_str() == "~" {
            return Err(ResolveRootError::NoHome);
        }
        Ok(Exempt {
            home: self.realpath(&home)?,
            config_home: self.realpath(&home.join(WIKI_DIR))?,
        })
    }

    /// Returns whether the root or its control folder is the user's config home.
    fn uses_config_home(&self, root: &Path, exempt: &Exempt) -> Result<bool, ResolveRootError> {
        Ok(same_folder(root, &exempt.config_home)
            || same_folder(&self.realpath(&root.join(WIKI_DIR))?, &exempt.config_home))
    }

    /// Returns whether `path` is reserved for the user's own settings.
    fn is_exempt(&self, path: &Path, exempt: &Exempt) -> Result<bool, ResolveRootError> {
        Ok(same_folder(path, &exempt.home) || self.uses_config_home(path, exempt)?)
    }

    /// Returns whether `path` declares a wiki's root, as v1's
    /// `_is_wiki_root` does: it holds the settings file, and it is neither
    /// the home directory nor the parent of the config home, where the
    /// user's config file has the settings file's name.
    fn is_wiki_root(&self, path: &Path, exempt: &Exempt) -> Result<bool, ResolveRootError> {
        Ok(path.join(SETTINGS).is_file() && !self.is_exempt(path, exempt)?)
    }

    /// Returns the declared root of `chain` nearest its start, as v1's
    /// `_wiki_roots` collects them.
    ///
    /// The whole chain is read, so a root nested in another is found.
    fn wiki_roots<'p>(
        &self,
        chain: impl Iterator<Item = &'p Path>,
        exempt: &Exempt,
    ) -> Result<Option<PathBuf>, ResolveRootError> {
        let mut roots = Vec::new();
        for folder in chain {
            if self.is_wiki_root(folder, exempt)? {
                roots.push(folder.to_path_buf());
            }
        }
        match roots.as_slice() {
            [] => Ok(None),
            [root] => Ok(Some(root.clone())),
            [nearest, .., farthest] => Err(ResolveRootError::Ambiguous {
                nearest: nearest.clone(),
                farthest: farthest.clone(),
            }),
        }
    }

    /// Returns the first declared root strictly below `path`, if any, as
    /// v1's `_nested_wiki_root` finds it: in the order the walk lists the
    /// folders.
    fn nested_wiki_root(
        &self,
        path: &Path,
        exempt: &Exempt,
        context: Context<'_>,
    ) -> Result<Option<PathBuf>, ResolveRootError> {
        walk(path, context, |folder| self.is_wiki_root(folder, exempt))
    }
}

/// Resolved paths keep the typed case. Compare identities too where the
/// folders exist, since the volume may treat two spellings as one.
fn same_folder(left: &Path, right: &Path) -> bool {
    left == right
        || matches!(
            (fs::metadata(left), fs::metadata(right)),
            (Ok(left), Ok(right)) if (left.dev(), left.ino()) == (right.dev(), right.ino())
        )
}

/// Keeps the resolver's message for both outputs. Only stderr quotes
/// names that could change the display.
fn resolver_notice(render: impl Fn(fn(&Path) -> String) -> String) -> Notice {
    Notice::ResolverNotice {
        text: render(path::py_display),
        diagnostic: render(|name| path::diagnostic(name).into_owned()),
    }
}

/// Returns the notice that a path inside a wiki resolves to the wiki's root.
fn inside_notice(path: &Path, enclosing: &Path) -> Notice {
    resolver_notice(|show| {
        format!(
            "{}: inside the wiki at {}; using that root",
            show(path),
            show(enclosing)
        )
    })
}

/// Returns the folder that tops the chain of indexed folders `folder` is in.
///
/// The climb stops at the root of the file system, where v1's climbs on
/// for ever.
fn topmost(folder: &Path) -> PathBuf {
    let mut top = folder;
    while let Some(parent) = top.parent().filter(|parent| parent.join(INDEX).is_file()) {
        top = parent;
    }
    top.to_path_buf()
}

/// Returns the folder `path` is in, as `pathlib` gives it: the root of the
/// file system is its own parent.
fn parent(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

/// Returns the first indexed folder strictly below `path`, if any, as v1's
/// `_indexed_dir_below` finds one.
///
/// v1 reads the folders in the order of their names, which changes only
/// which one it finds, and every caller asks only whether there is one.
///
/// # Errors
///
/// Returns [`Interrupted`] where `context` asks the run to stop.
fn indexed_dir_below(path: &Path, context: Context<'_>) -> Result<Option<PathBuf>, Interrupted> {
    walk(path, context, |folder| Ok(folder.join(INDEX).is_file()))
}

/// Returns the first indexed folder below `root` that is reached only
/// through a folder that is not indexed, as v1's `_island_wiki_root` finds
/// it: v1 lists each folder's entries in the order of their names and reads
/// the folders it meets last first.
///
/// # Errors
///
/// Returns [`ResolveWikiError::ListFolder`] for a folder that cannot be
/// listed, and [`ResolveWikiError::Interrupted`] where `context` asks the
/// run to stop.
fn island_wiki_root(
    root: &Path,
    context: Context<'_>,
) -> Result<Option<PathBuf>, ResolveWikiError> {
    let mut stack = vec![(root.to_path_buf(), true)];
    while let Some((folder, attached)) = stack.pop() {
        context.check_interrupt()?;
        let mut names = list(&folder).map_err(|error| ResolveWikiError::ListFolder {
            text: format!(
                "{}: {}",
                codec::os_error_text(&error),
                path::py_repr(&folder)
            ),
        })?;
        // NOTE: Python sorts the names by their code points, a byte that
        // does not decode as its surrogate, so the name's code points are the
        // key, never its bytes.
        names.sort_by(|left, right| {
            codec::decode_surrogateescape(left.as_bytes())
                .cmp(codec::decode_surrogateescape(right.as_bytes()))
        });
        for name in names {
            let child = folder.join(&name);
            if name.as_bytes().starts_with(b".") || is_link(&child) || !child.is_dir() {
                continue;
            }
            let indexed = child.join(INDEX).is_file();
            if indexed && !attached {
                return Ok(Some(child));
            }
            stack.push((child, attached && indexed));
        }
    }
    Ok(None)
}

/// Walks the folders below `top` from the top down, as `os.walk` does with
/// the names whose first character is a dot left out, and returns the first
/// folder `found` answers yes for.
///
/// Each folder's subfolders are put to `found` in the order the folder lists
/// them, links to folders among them, and the walk then enters each that is
/// no link, in that order. A folder that cannot be listed is passed over.
/// `context` is checked before each folder is listed.
fn walk<E: From<Interrupted>>(
    top: &Path,
    context: Context<'_>,
    mut found: impl FnMut(&Path) -> Result<bool, E>,
) -> Result<Option<PathBuf>, E> {
    let mut stack = vec![top.to_path_buf()];
    while let Some(folder) = stack.pop() {
        context.check_interrupt()?;
        let Some(names) = subfolders(&folder) else {
            continue;
        };
        for name in &names {
            let child = folder.join(name);
            if found(&child)? {
                return Ok(Some(child));
            }
        }
        for name in names.iter().rev() {
            let child = folder.join(name);
            if !is_link(&child) {
                stack.push(child);
            }
        }
    }
    Ok(None)
}

/// Returns the names of the subfolders of `folder` whose first character is
/// no dot, in the order the folder lists them, or `None` where it cannot be
/// listed: an entry is a folder where it is one or links to one, as
/// `os.walk` reads it.
fn subfolders(folder: &Path) -> Option<Vec<OsString>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        if name.as_bytes().starts_with(b".") {
            continue;
        }
        let is_dir =
            |kind: fs::FileType| kind.is_dir() || (kind.is_symlink() && entry.path().is_dir());
        if entry.file_type().is_ok_and(is_dir) {
            names.push(name);
        }
    }
    Some(names)
}

/// Returns the names of the entries of `folder`, in the order it lists them.
fn list(folder: &Path) -> Result<Vec<OsString>, io::Error> {
    fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect()
}

/// Returns whether `path` is a link, as `os.path.islink` reads it: a path
/// that cannot be read is none.
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
}
