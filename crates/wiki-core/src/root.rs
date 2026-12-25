//! Wiki discovery and root validation.
//!
//! A `.wiki/settings.json` declares a root. Without one, the wiki starts at
//! the top of a continuous chain of folders with `_index.md`. The user's
//! global settings have the same name as a wiki's marker, so discovery
//! excludes the home directory and paths that share its configuration.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::codec;
use wiki_pytext::path;
use wiki_pytext::path::RealpathError;

use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::filesystem::FileId;
use crate::name;
use crate::notice::Notice;
use crate::run::Run;
use crate::settings::SETTINGS;
use crate::settings::WIKI_DIR;
use crate::walk::INDEX;

mod descendants;

/// The last fallback for a command run from a project folder.
const DEFAULT_WIKI_NAME: &str = "wiki";

/// A Python engine hook that the Rust engine cannot run.
pub(crate) const HOOK: &str = ".wiki/wiki.py";

/// The process locations used during root discovery.
#[derive(Debug, Clone, Copy)]
pub struct Places<'a> {
    /// The working folder or its lookup error. Absolute paths need neither.
    pub cwd: Result<&'a Path, &'a io::Error>,
    /// The user's home from `HOME` or the system user database.
    pub home: Option<&'a Path>,
}

/// How to handle a path inside an enclosing wiki.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inside {
    /// Use the enclosing root and emit a notice.
    Resolve,
    /// Refuse to change the root, because doing so could redirect a write.
    Refuse,
}

/// A failure of [`resolve_wiki_root`] or [`enclosing_wiki_root`].
#[derive(Debug, thiserror::Error)]
pub enum ResolveRootError {
    /// Multiple folders along one path declare a wiki.
    #[error(
        "Ambiguous wiki root: {} is nested inside the wiki at {} (two {SETTINGS} markers on one path).",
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
        "Could not locate {SETTINGS}, {INDEX}, or {DEFAULT_WIKI_NAME}/{INDEX} from the current directory."
    )]
    NotFound,
    /// The working folder cannot be read.
    #[error("{text}")]
    Cwd {
        /// Python's text for the error.
        text: String,
    },
    /// The user's home is unavailable or the path names another user's home.
    #[error("Could not determine home directory.")]
    NoHome,
    /// A path holds a NUL.
    #[error(transparent)]
    Realpath(#[from] RealpathError),
    /// The run was asked to stop during a walk below a folder.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// A failure to discover or validate a wiki with [`resolve_wiki`].
#[derive(Debug, thiserror::Error)]
pub enum ResolveWikiError {
    /// The root cannot be found.
    #[error(transparent)]
    Root(ResolveRootError),
    /// [`Inside::Refuse`] prevents a climb to the enclosing wiki.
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
        "No wiki at: {} (missing {SETTINGS} and {INDEX}).",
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
    /// An unindexed folder separates the undeclared root from an indexed subtree.
    #[error(
        "Path encloses the wiki at: {}, islanded from this tree by an unindexed folder; run the command with --path {}, or index the folder between them to make it part of this wiki.",
        path::diagnostic(.island),
        path::diagnostic(.island)
    )]
    Islands {
        /// The indexed folder.
        island: PathBuf,
    },
    /// A folder cannot be listed while checking for disconnected indexes.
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

from_interruptible!(ResolveWikiError, ResolveRootError, Root);

/// Resolved locations reserved for the user's global configuration.
#[derive(Debug)]
pub(crate) struct Exempt {
    /// The home directory.
    pub(crate) home: PathBuf,
    /// The user's global `.wiki` folder.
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

/// Finds and validates the wiki a command will use.
///
/// [`resolve_wiki_root`] selects a path. An explicit declaration there wins
/// even inside another wiki. Otherwise `inside` decides whether to climb
/// to an enclosing root. An undeclared wiki cannot absorb a declared wiki
/// or an indexed subtree separated by an unindexed folder.
///
/// Notices report a climb, missing settings or index, and an index above
/// a declared root. Hook refusal comes last. Linked external wikis do not
/// go through this check.
///
/// # Errors
///
/// Returns [`ResolveWikiError`] if discovery fails, the path or wiki is
/// refused, a hook exists or the scan is interrupted. Notices emitted
/// before an error stay in the [`Run`].
pub fn resolve_wiki(
    path: Option<&Path>,
    fallbacks: &[PathBuf],
    inside: Inside,
    places: &Places<'_>,
    context: Context<'_>,
) -> Run<ResolvedWiki, ResolveWikiError> {
    Run::collect(|notices| {
        let selected = resolve_wiki_root(path, fallbacks, places, context)?;
        // A fallback may be a link. Check the target's ancestors but keep
        // the selected link for the writer's symlink checks.
        let expanded = places.expanduser(&selected)?;
        let mut root = places.realpath(&expanded)?;
        let exempt = places.exempt()?;
        if places.is_exempt(&root, &exempt)? {
            return Err(ResolveWikiError::Reserved { root });
        }

        let (declared, enclosing) = if root.join(SETTINGS).is_file() {
            (true, None)
        } else if let Some(parent) = places.declared_root(root.ancestors().skip(1), &exempt)? {
            (true, Some(parent))
        } else {
            (false, enclosing_index_chain(&root))
        };
        if let Some(enclosing) = enclosing {
            if inside == Inside::Refuse {
                return Err(ResolveWikiError::Inside { enclosing });
            }
            // A repeated project-relative path like `--path docs` from inside
            // docs can be absent. A file cannot stand for the enclosing wiki.
            if fs::metadata(&root).is_ok_and(|entry| !entry.is_dir()) {
                return Err(ResolveWikiError::NotFolder { root });
            }
            // Declared ancestors have already passed the exemption check.
            if !declared && places.is_exempt(&enclosing, &exempt)? {
                return Err(ResolveWikiError::Reserved { root: enclosing });
            }
            notices.push(resolver_notice(|show| {
                format!(
                    "{}: inside the wiki at {}; using that root",
                    show(&root),
                    show(&enclosing)
                )
            }));
            root = enclosing;
        }

        if declared {
            report_indexes(&root, notices);
        } else {
            places.check_undeclared(&root, &exempt, context, notices)?;
        }
        refuse_hook(&root)?;
        Ok(ResolvedWiki { root, selected })
    })
}

/// Selects a candidate root, resolving an explicit path without validating it.
///
/// With no path, a declaration in the working folder or its ancestors wins.
/// Otherwise discovery climbs the nearest index chain, unless the working
/// folder is unindexed and contains an indexed subtree of its own. It then
/// tries `fallbacks` in order and finally the local `wiki` folder. Each
/// fallback must be declared or indexed.
///
/// # Errors
///
/// Returns [`ResolveRootError::Ambiguous`] for multiple declared ancestors,
/// [`ResolveRootError::NotFound`] for no candidate, and
/// [`ResolveRootError::Interrupted`] for a cancelled search. Path expansion
/// can also fail with [`ResolveRootError::Cwd`], [`ResolveRootError::NoHome`]
/// or [`ResolveRootError::Realpath`].
pub fn resolve_wiki_root(
    path: Option<&Path>,
    fallbacks: &[PathBuf],
    places: &Places<'_>,
    context: Context<'_>,
) -> Result<PathBuf, ResolveRootError> {
    if let Some(path) = path.filter(|path| !path.as_os_str().is_empty()) {
        let expanded = places.expanduser(path)?;
        return places.realpath(&expanded);
    }
    let cwd = places.realpath(places.cwd()?)?;
    let exempt = places.exempt()?;
    if let Some(root) = places.declared_root(cwd.ancestors(), &exempt)? {
        return Ok(root);
    }
    // A project with its own wiki should not climb to an outer index.
    // Only scan below the project if there is an index to climb to.
    context.check_interrupt()?;
    if let Some(folder) = cwd.ancestors().find(|folder| folder.join(INDEX).is_file())
        && (folder == cwd.as_path() || !descendants::has_index(&cwd, context)?)
    {
        return Ok(index_chain_root(folder));
    }
    let project_wiki = cwd.join(DEFAULT_WIKI_NAME);
    for candidate in fallbacks.iter().chain([&project_wiki]) {
        if places.is_declared(candidate, &exempt)? || candidate.join(INDEX).is_file() {
            return Ok(candidate.clone());
        }
    }
    Err(ResolveRootError::NotFound)
}

/// Returns the declared wiki root strictly above `path`, if any.
///
/// # Errors
///
/// Returns [`ResolveRootError::Ambiguous`] for multiple declared ancestors
/// or a [`ResolveRootError`] if the global configuration cannot be located.
pub fn enclosing_wiki_root(
    path: &Path,
    places: &Places<'_>,
) -> Result<Option<PathBuf>, ResolveRootError> {
    let exempt = places.exempt()?;
    places.declared_root(path.ancestors().skip(1), &exempt)
}

/// Returns the absolute paths a writer must check for symlinks.
///
/// A relative argument or automatic discovery also uses the working folder.
/// Its logical shell path comes first so
/// [`tracked::refuse_linked_wiki`](crate::tracked::refuse_linked_wiki) can see
/// links hidden by the process's physical working folder. Only the selected
/// fallback counts. An unused link might point to the same root as a climb
/// from the working folder.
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
    /// The user's home directory holds the global settings.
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

/// Refuses to initialize a wiki that shares global settings or nests in another.
///
/// A declared ancestor always rules out initialization. An indexed ancestor
/// also rules it out unless the target already declares its own root.
///
/// # Errors
///
/// Returns [`RefuseInitError::Home`] or [`RefuseInitError::Config`] for a
/// reserved location, [`RefuseInitError::Inside`] for an enclosing wiki,
/// or [`RefuseInitError::Root`] for a discovery failure.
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
    let mut enclosing = places.declared_root(path.ancestors().skip(1), &exempt)?;
    if enclosing.is_none() && !path.join(SETTINGS).is_file() {
        enclosing = path
            .ancestors()
            .skip(1)
            .find(|ancestor| ancestor.join(INDEX).is_file())
            .map(index_chain_root);
    }
    match enclosing {
        Some(enclosing) => Err(RefuseInitError::Inside { enclosing }),
        None => Ok(()),
    }
}

/// Reports a missing root index and any index in its parent folder.
fn report_indexes(root: &Path, notices: &mut Vec<Notice>) {
    if !root.join(INDEX).is_file() {
        notices.push(resolver_notice(|show| format!(
            "{}: wiki root is missing its {INDEX}; restore it from git or run `wiki update` to rebuild it",
            show(root)
        )));
    }
    let above = parent(root).join(INDEX);
    if above.is_file() {
        notices.push(resolver_notice(|show| format!(
            "{} extends above the wiki root at {} (a foreign or damaged outer index; the root is declared by {SETTINGS})",
            show(&above),
            show(root)
        )));
    }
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
    fn cwd(&self) -> Result<&Path, ResolveRootError> {
        self.cwd.map_err(|error| ResolveRootError::Cwd {
            text: codec::os_error_text(error),
        })
    }

    /// Reading the working folder can fail, so only relative paths ask for it.
    fn realpath(&self, path: &Path) -> Result<PathBuf, ResolveRootError> {
        let cwd = if path.is_absolute() {
            Path::new("/")
        } else {
            self.cwd()?
        };
        Ok(path::realpath(path, cwd)?)
    }

    /// Python's `expanduser` removes trailing slashes and treats an empty
    /// `HOME` as the filesystem root.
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

    /// Expands a leading `~` even after dot components, as `pathlib` does.
    fn expanduser(&self, path: &Path) -> Result<PathBuf, ResolveRootError> {
        let (anchor, mut parts) = name::parts(path.as_os_str().as_bytes());
        let first = parts.next().unwrap_or_default();
        if !anchor.is_empty() || !first.starts_with(b"~") {
            return Ok(path.to_path_buf());
        }
        // The engine does not look up other users' homes.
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

    /// Resolves the user's global settings folder separately in case it is a link.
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

    fn is_declared(&self, path: &Path, exempt: &Exempt) -> Result<bool, ResolveRootError> {
        Ok(path.join(SETTINGS).is_file() && !self.is_exempt(path, exempt)?)
    }

    /// Scans the whole chain so ambiguity names the nearest and farthest roots.
    fn declared_root<'p>(
        &self,
        chain: impl Iterator<Item = &'p Path>,
        exempt: &Exempt,
    ) -> Result<Option<PathBuf>, ResolveRootError> {
        let mut roots = Vec::new();
        for folder in chain {
            if self.is_declared(folder, exempt)? {
                roots.push(folder);
            }
        }
        match roots.as_slice() {
            [] => Ok(None),
            [root] => Ok(Some(root.to_path_buf())),
            [nearest, .., farthest] => Err(ResolveRootError::Ambiguous {
                nearest: nearest.to_path_buf(),
                farthest: farthest.to_path_buf(),
            }),
        }
    }

    /// A declared wiki anywhere below the root takes precedence over
    /// disconnected indexes, even if a scan for those indexes would fail.
    fn check_undeclared(
        &self,
        root: &Path,
        exempt: &Exempt,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<(), ResolveWikiError> {
        if !root.join(INDEX).is_file() {
            return Err(ResolveWikiError::NoWiki {
                root: root.to_path_buf(),
            });
        }
        if let Some(nested) =
            descendants::find(root, context, |folder| self.is_declared(folder, exempt))?
        {
            return Err(ResolveWikiError::Encloses { nested });
        }
        if let Some(island) = descendants::island(root, context)? {
            return Err(ResolveWikiError::Islands { island });
        }
        // Only absence warrants recovery advice. The settings reader
        // diagnoses unreadable files and other entries at the marker path.
        if let Err(error) = fs::metadata(root.join(SETTINGS))
            && error.kind() == io::ErrorKind::NotFound
        {
            notices.push(resolver_notice(|show| format!(
                "{}: {SETTINGS} missing; restore it from git, or run `wiki update` to recreate it with default settings",
                show(root)
            )));
        }
        Ok(())
    }
}

/// Resolved paths keep the typed case. Compare identities too where the
/// folders exist, since the volume may treat two spellings as one.
fn same_folder(left: &Path, right: &Path) -> bool {
    left == right
        || matches!(
            (fs::metadata(left), fs::metadata(right)),
            (Ok(left), Ok(right)) if FileId::of(&left) == FileId::of(&right)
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

/// An unindexed folder can belong to the nearest indexed ancestor across a gap.
/// An indexed folder starts its own chain if its parent lacks an index.
fn enclosing_index_chain(path: &Path) -> Option<PathBuf> {
    let ancestor = if path.join(INDEX).is_file() {
        Some(parent(path)).filter(|folder| folder.join(INDEX).is_file())
    } else {
        path.ancestors()
            .skip(1)
            .find(|folder| folder.join(INDEX).is_file())
    };
    ancestor.map(index_chain_root)
}

/// Climbs consecutive indexed parents, stopping at the filesystem root.
fn index_chain_root(folder: &Path) -> PathBuf {
    let mut top = folder;
    while let Some(parent) = top.parent().filter(|parent| parent.join(INDEX).is_file()) {
        top = parent;
    }
    top.to_path_buf()
}

/// `pathlib` treats the filesystem root as its own parent.
fn parent(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}
