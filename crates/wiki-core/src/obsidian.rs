//! The Obsidian integration, v1's `Wiki.update_config` and
//! `wiki/core/_obsidian.py`: the staged `.wiki/obsidian/` config, seeded from
//! the bundled template, installed into the vault's `.obsidian/`, with the
//! pinned plugin code downloaded and the bundled plugin copied and enabled.
//!
//! Every file a run writes is v1's, byte for byte and mode for mode. A plugin
//! download runs `curl`, so a machine without it finishes setup as one
//! offline does, with a warning that says to run the command again.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::fs::OpenOptions;
use std::io;
use std::io::Read as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use include_dir::Dir;
use include_dir::DirEntry;
use sha2::Digest as _;
use sha2::Sha256;
use wiki_pytext::codec;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::LoadError;
use wiki_pytext::json::Value;
use wiki_pytext::path;
use wiki_pytext::repr;
use wiki_pytext::text;

use crate::asset;
use crate::child;
use crate::child::Finished;
use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::filesystem;
use crate::filesystem::MakeFoldersError;
use crate::filesystem::WriteAtomicError;
use crate::git;
use crate::git::Git;
use crate::notice::Notice;
use crate::run::Run;
use crate::settings::WIKI_DIR;
use crate::sweep;
use crate::sweep::Asked;
use crate::sweep::SweepError;

/// The variable that keeps a run from downloading plugin code.
pub const OFFLINE_MODE: &str = "OFFLINE_MODE";

/// The staged config, below a wiki's root.
const STAGED: &str = ".wiki/obsidian";

/// The vault's config folder, below a wiki's root.
const VAULT: &str = ".obsidian";

/// A plugin whose code is downloaded from a pinned release.
struct Pinned {
    /// The plugin's id, the name of its folder.
    id: &'static str,
    /// The release's URL, with `{asset}` for an asset's name.
    url: &'static str,
    /// Each asset, with the SHA-256 digest it is pinned to, in the order
    /// they are fetched: a release asset can change upstream, so the digest
    /// is trusted and never the URL.
    assets: [(&'static str, &'static str); 2],
}

/// The plugins whose code is downloaded.
const DOWNLOADED: [Pinned; 1] = [Pinned {
    id: "obsidian-front-matter-title-plugin",
    url: "https://github.com/snezhig/obsidian-front-matter-title/releases/download/4.1.0/{asset}",
    assets: [
        (
            "main.js",
            "56c4a50a9536a42144902a9e0ba8250db768f6ed92592ab85ae8e98ec3335393",
        ),
        (
            "manifest.json",
            "d6df75d19bb005e9b4b05b7f5edc175070420dd85fab11950b9e39f5aebe4648",
        ),
    ],
}];

/// The plugins the binary ships, copied into every vault and enabled.
const BUNDLED: [&str; 1] = ["wiki-root-links"];

/// The files of a bundled plugin, copied by name, so nothing else in its
/// folder reaches a vault.
const BUNDLED_ASSETS: [&str; 2] = ["main.js", "manifest.json"];

/// The keys of `app.json` seeded where the vault holds none of its own:
/// absolute new links make Obsidian's autocomplete write the spelling lint
/// reads.
const APP_DEFAULTS: [(&str, &str); 1] = [("newLinkFormat", "absolute")];

/// The seconds a download waits to connect, and for a byte once connected,
/// v1's socket timeout.
const TIMEOUT_SECONDS: &str = "10";

/// Where the top-level files of a staged config are read from.
enum StagedConfig<'a> {
    /// The staged config that stands, at this path.
    Folder(&'a Path),
    /// The bundled template, which a run seeds where none stands.
    Template,
}

impl StagedConfig<'_> {
    /// Returns the name of each top-level `.json` file, in the order of
    /// their code points, but for a dot-named one ([`sorted_names`]).
    fn json_names(&self) -> Result<Vec<OsString>, ConfigError> {
        let names = match self {
            Self::Folder(folder) => sorted_names(folder)?,
            Self::Template => {
                let mut names: Vec<OsString> = asset::OBSIDIAN
                    .files()
                    .filter_map(|file| file.path().file_name())
                    .filter(|name| !name.as_bytes().starts_with(b"."))
                    .map(OsStr::to_os_string)
                    .collect();
                names.sort();
                names
            }
        };
        Ok(names
            .into_iter()
            .filter(|name| name.as_bytes().ends_with(b".json"))
            .collect())
    }

    /// Refuses what stops the copy of each staged plugin into the vault's
    /// plugins folder `plugins` part way ([`refuse_copy_kinds`]), a symlink
    /// git tracks or cannot tell of among it ([`refuse_link`]), and, where
    /// `online`, a path of the wrong kind where a pinned plugin's download
    /// writes.
    fn refuse_plugin_kinds(
        &self,
        root: &Path,
        plugins: &Path,
        online: bool,
        links: &TrackedLinks<'_>,
    ) -> Result<(), ConfigError> {
        match self {
            Self::Folder(folder) => {
                let source = folder.join("plugins");
                if !fs::metadata(&source).is_ok_and(|metadata| metadata.is_dir()) {
                    return Ok(());
                }
                refuse_link(root, &source, links)?;
                for name in sorted_names(&source)? {
                    let from = source.join(&name);
                    if fs::metadata(&from).is_ok_and(|metadata| metadata.is_dir()) {
                        let target = plugins.join(&name);
                        refuse_copy_kinds(root, &from, &target, links)?;
                        if online {
                            refuse_download_kinds(root, &name, &target, Some(&from))?;
                        }
                    }
                }
            }
            Self::Template => {
                let source = asset::OBSIDIAN
                    .get_dir("plugins")
                    .expect("the template should hold its plugins");
                for (name, entry) in visible(source.entries()) {
                    if let DirEntry::Dir(child) = entry {
                        let target = plugins.join(name);
                        refuse_template_kinds(root, child, &target, links)?;
                        if online {
                            refuse_download_kinds(root, name, &target, None)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Returns the bytes of the top-level file `name` of the staged config
    /// of the wiki at `root`, refused where it is a symlink git tracks or
    /// cannot tell of, as `links` finds, where the check reads it.
    fn read(
        &self,
        root: &Path,
        name: &OsStr,
        links: Option<&TrackedLinks<'_>>,
    ) -> Result<Vec<u8>, ConfigError> {
        match self {
            Self::Folder(folder) => {
                let path = folder.join(name);
                if let Some(links) = links {
                    refuse_link(root, &path, links)?;
                }
                read_regular(root, &path)
            }
            Self::Template => Ok(asset::OBSIDIAN
                .get_file(Path::new(name))
                .expect("a listed file of the template should be there")
                .contents()
                .to_vec()),
        }
    }
}

/// The symlinks a repository's index holds below a folder that holds a
/// `.git`, each by the device and inode of the link, or the line git failed
/// with ([`index_links`]).
type IndexLinks = Result<HashSet<(u64, u64)>, String>;

/// The symlinks git tracks, listed for each folder holding a `.git` above a
/// link the install's check meets ([`TrackedLinks::tracking`]) and kept for
/// the run.
struct TrackedLinks<'a> {
    /// The run's git.
    git: &'a Git,
    /// The run's context.
    context: Context<'a>,
    /// The links each folder's index holds, by the folder.
    listed: RefCell<HashMap<PathBuf, IndexLinks>>,
}

/// Whether git tracks a symlink.
enum Tracking {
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
    fn new(git: &'a Git, context: Context<'a>) -> Self {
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
    /// Returns [`ConfigError::Git`] where git cannot be started for a reason
    /// other than a missing file (see [`Git::run`]) or where a pipe fails,
    /// and [`ConfigError::Interrupted`] where the run is asked to stop.
    fn tracking(&self, path: &Path, link: &fs::Metadata) -> Result<Tracking, ConfigError> {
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

/// `OFFLINE_MODE` holds a value other than `true` or `false`.
#[derive(Debug, thiserror::Error)]
#[error("{OFFLINE_MODE} must be \"true\" or \"false\", got {shown}.")]
pub struct OfflineModeError {
    /// The value, as Python's `repr` writes it.
    shown: String,
}

/// The failure of [`update_config`] and [`seed_template`], where v1 raises,
/// in v1's words or in Python's.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// `OFFLINE_MODE` holds a value other than `true` or `false`.
    #[error(transparent)]
    Offline(#[from] OfflineModeError),
    /// The settings file cannot be restored, or the wiki is of the legacy
    /// layout, or git holds the missing file.
    #[error(transparent)]
    Settings(SweepError),
    /// A folder cannot be made.
    #[error(transparent)]
    Folder(#[from] MakeFoldersError),
    /// A file or folder cannot be read or listed.
    #[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
    Io {
        /// The file or folder the failed call names.
        path: PathBuf,
        /// The error of the call.
        error: io::Error,
    },
    /// A file the install reads, of the staged config or the vault, is not
    /// a regular file, such as a FIFO, whose read would wait for a writer,
    /// in v1's words.
    #[error("Cannot read {} (not a regular file).", path::py_display(.path))]
    NotFile {
        /// The file, below the root.
        path: PathBuf,
    },
    /// A file of a staged plugin the install copies is not a regular file,
    /// found before the install writes.
    #[error(
        "Cannot install the Obsidian config: {} is not a regular file.",
        path::py_display(.path)
    )]
    NotRegular {
        /// The file, below the root.
        path: PathBuf,
    },
    /// A file of a staged plugin the install copies cannot be read, found
    /// before the install writes.
    #[error(
        "Cannot install the Obsidian config: {} cannot be read ({reason}).",
        path::py_display(.path)
    )]
    Unreadable {
        /// The file, below the root.
        path: PathBuf,
        /// Why it cannot be read, as Python's `strerror` gives it.
        reason: String,
    },
    /// A folder the install makes stands as something else, such as a file
    /// or a broken link.
    #[error(
        "Cannot install the Obsidian config: {} is not a folder.",
        path::py_display(.path)
    )]
    NotFolder {
        /// The folder, below the root.
        path: PathBuf,
    },
    /// A file the install writes stands as a folder.
    #[error("Cannot install the Obsidian config: {} is a folder.", path::py_display(.path))]
    IsFolder {
        /// The file, below the root.
        path: PathBuf,
    },
    /// A folder the install writes in, or a file or folder it reads, is a
    /// symlink git tracks: a clone's committed link would have the install
    /// write or read where it leads, which may be outside the wiki or a file
    /// git does not track, such as one in `.git`.
    #[error(
        "Cannot install the Obsidian config: {} is a symlink git tracks.",
        path::py_display(.path)
    )]
    TrackedLink {
        /// The link, below the root.
        path: PathBuf,
    },
    /// A folder the install writes in, or a file or folder it reads, is a
    /// symlink below a `.git` where git is missing or fails, so git cannot
    /// tell whether it tracks the link.
    #[error(
        "Cannot install the Obsidian config: {} is a symlink, and git could not tell whether it \
        is tracked ({failure}).",
        path::py_display(.path)
    )]
    UncheckedLink {
        /// The link, below the root.
        path: PathBuf,
        /// The line git failed with, or what stopped it.
        failure: String,
    },
    /// git cannot be run for a reason other than a missing file (see
    /// [`Git::run`]), or a pipe to it fails.
    #[error(transparent)]
    Git(RunChildError),
    /// A file cannot be written.
    #[error(transparent)]
    Write(WriteAtomicError),
    /// A file of the staged config holds an integer past Python's digit
    /// limit, which v1 names no file for.
    #[error("{0}")]
    StagedJson(LoadError),
    /// A JSON file is not UTF-8, or one of the vault's does not read as
    /// JSON: the file, as v1 names it, and why.
    #[error("Malformed JSON in {name}: {reason}")]
    MalformedJson {
        /// The file, below the root.
        name: String,
        /// Why it does not read.
        reason: String,
    },
    /// The staged value and the vault's are of kinds that do not merge, as
    /// Python's `TypeError` names them.
    #[error("Cannot merge {source_kind} into {target_kind}: .obsidian/{name}")]
    Merge {
        /// The kind of the staged value.
        source_kind: &'static str,
        /// The kind of the vault's value.
        target_kind: &'static str,
        /// The vault's file.
        name: String,
    },
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<SweepError> for ConfigError {
    fn from(error: SweepError) -> Self {
        match error {
            SweepError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Settings(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<RunChildError> for ConfigError {
    fn from(error: RunChildError) -> Self {
        match error {
            RunChildError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Git(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WriteAtomicError> for ConfigError {
    fn from(error: WriteAtomicError) -> Self {
        match error {
            WriteAtomicError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Write(error),
        }
    }
}

/// Returns whether `value`, the value of `OFFLINE_MODE`, keeps a run from
/// downloading, as v1's `_is_offline` reads it: `true` in any case and with
/// white space about it, where a missing or empty value, or `false`, does
/// not.
///
/// # Errors
///
/// Returns [`OfflineModeError`] for any other value.
pub fn is_offline(value: Option<&OsStr>) -> Result<bool, OfflineModeError> {
    let bytes = value.map_or(&b""[..], OsStr::as_bytes);
    let Ok(value) = str::from_utf8(bytes) else {
        return Err(OfflineModeError {
            shown: repr::py_repr_code_points(stripped_lower(bytes).into_iter()),
        });
    };
    let value = text::lower(text::strip(value));
    match value.as_str() {
        "true" => Ok(true),
        "false" | "" => Ok(false),
        _ => Err(OfflineModeError {
            shown: repr::py_repr(&value),
        }),
    }
}

/// Seeds the staged config of the wiki at `root` from the bundled template
/// where nothing stands at its path, as v1's `seed_template` does: `init`
/// seeds a new wiki, and [`update_config`] a tree whose `.wiki/` was lost
/// or never held one. A staged config that stands is left as it is.
///
/// Each file and folder takes the mode an ordinary create gives it, as v1
/// copies the template, never the package's.
///
/// # Errors
///
/// Returns [`ConfigError::Folder`] where a folder cannot be made,
/// [`ConfigError::Write`] where a file cannot be written, and
/// [`ConfigError::Interrupted`] where `context` asks the run to stop.
pub fn seed_template(root: &Path, context: Context<'_>) -> Result<(), ConfigError> {
    let staged = root.join(STAGED);
    if fs::metadata(&staged).is_ok() {
        return Ok(());
    }
    write_template(&asset::OBSIDIAN, &staged, context)
}

/// Installs the staged config of the wiki at `root` into its vault, as v1's
/// `update_config` does, and returns the warnings of a setup left
/// unfinished, such as a plugin that is not downloaded.
///
/// `offline` is the value of `OFFLINE_MODE`, checked first, and `env` the
/// environment `curl` runs in. A missing settings file is restored first,
/// with its notice, and a missing staged config seeded from the template.
/// Then each staged plugin's folder is copied into the vault's plugins, and
/// a pinned plugin's code downloaded beside it, both assets or neither, each
/// checked against its digest; each bundled plugin is written into the
/// vault; each top-level `.json` file of the staged config is written into
/// the vault where it holds none, and merged into the vault's own where it
/// does ([`merge_settings`]); the bundled plugins are enabled; and each key
/// of `app.json` the vault holds no value for is seeded, each of these files
/// read and merged before any is written. Other plugins, and a value the
/// vault already holds, are left as they are. A dot-named entry of the
/// staged config, such as an AppleDouble file, is passed over, and a file or
/// folder the run makes takes the mode an ordinary create gives it.
///
/// `init` and `config` run [`check_vault`] first, which checks every folder
/// this function makes and every file it writes, so a step added here gets
/// its check there in the same change.
///
/// # Errors
///
/// Returns the failure v1 raises first, each described at [`ConfigError`].
/// The files written before it stay written, and the notices emitted before
/// it stay in the [`Run`].
pub fn update_config(
    git: &Git,
    root: &Path,
    offline: Option<&OsStr>,
    env: &[(OsString, OsString)],
    context: Context<'_>,
) -> Run<Vec<String>, ConfigError> {
    let mut notices = Vec::new();
    let result = updated(git, root, offline, env, context, &mut notices);
    Run { result, notices }
}

/// Merges `source`, the value of a top-level `.json` file of the staged
/// config, into `target`, the value of the vault's file `name`, as v1's
/// `merge_settings` does: an array takes each item of the staged one it
/// lacks, as Python's `in` compares them, and an object is merged key by key
/// (`merge_objects`).
///
/// # Errors
///
/// Returns [`ConfigError::Merge`] where the two are not both arrays or both
/// objects.
pub fn merge_settings(target: &Value, source: &Value, name: &str) -> Result<Value, ConfigError> {
    match (target, source) {
        (Value::List(target), Value::List(source)) => {
            let mut merged = target.clone();
            for item in source {
                if !merged.iter().any(|kept| python_eq(kept, item)) {
                    merged.push(item.clone());
                }
            }
            Ok(Value::List(merged))
        }
        (Value::Dict(target), Value::Dict(source)) => {
            Ok(Value::Dict(merge_objects(target, source)))
        }
        _ => Err(ConfigError::Merge {
            source_kind: kind(source),
            target_kind: kind(target),
            name: name.to_owned(),
        }),
    }
}

/// Checks what the install of the staged config of the wiki at `root`
/// writes, as v1's `_check_vault` does, and writes nothing: `init` and
/// `config` check before their first write, so an install ([`update_config`])
/// that would stop part way is refused with the tree as it was. Each folder
/// the install makes must be missing or a folder, each file it writes must be
/// no folder, and each vault file it merges must read and merge. Each file of
/// a staged plugin it copies must be a regular file it can read, and, where
/// `offline`, the value of `OFFLINE_MODE`, leaves the run online, each file a
/// pinned plugin's download writes must be no folder, in the vault or staged.
/// Where no staged config stands, the bundled template the install seeds is
/// read in its place.
///
/// No folder the install writes in, and no file or folder it reads, may be
/// a symlink git tracks, one the index of the repository that holds its
/// folder holds, `.wiki` among them: a clone's committed link would have the
/// install write a file outside the wiki, such as a tool's settings, or copy
/// one into the vault, such as a private key, and a link that stays in the
/// wiki can lead to a file git does not track, such as one in `.git`. A link
/// git does not track is the user's own, such as an `.obsidian` folder
/// shared between vaults, and the install follows it. A link in a repository
/// where git cannot tell is refused too. A file the install writes that is a
/// link is replaced, never followed.
///
/// # Errors
///
/// Returns [`ConfigError::Offline`] for a value of `OFFLINE_MODE` other than
/// `true` or `false`, [`ConfigError::Git`] where git cannot be run,
/// [`ConfigError::NotFolder`] and [`ConfigError::IsFolder`] for a path of
/// the wrong kind, [`ConfigError::TrackedLink`] for a symlink git tracks,
/// [`ConfigError::UncheckedLink`] for one git cannot tell of,
/// [`ConfigError::NotRegular`] and [`ConfigError::Unreadable`] for a staged
/// plugin's file the copy cannot read, the failure [`update_config`] returns
/// for a file it reads or merges, or a folder of the staged config it lists,
/// and [`ConfigError::Interrupted`] where `context` asks the run to stop.
pub fn check_vault(
    git: &Git,
    root: &Path,
    offline: Option<&OsStr>,
    context: Context<'_>,
) -> Result<(), ConfigError> {
    let online = !is_offline(offline)?;
    let staged = root.join(STAGED);
    let plugins = root.join(VAULT).join("plugins");
    let links = TrackedLinks::new(git, context);
    // The folders the install makes, then the files it writes in each
    // plugin's folder, in the order it makes them.
    refuse_link(root, &root.join(WIKI_DIR), &links)?;
    refuse_not_folder(root, &staged, &links)?;
    let source = if fs::metadata(&staged).is_ok() {
        StagedConfig::Folder(&staged)
    } else {
        StagedConfig::Template
    };
    refuse_not_folder(root, &root.join(VAULT), &links)?;
    refuse_not_folder(root, &plugins, &links)?;
    source.refuse_plugin_kinds(root, &plugins, online, &links)?;
    for id in BUNDLED {
        let target = plugins.join(id);
        refuse_not_folder(root, &target, &links)?;
        for name in BUNDLED_ASSETS {
            refuse_folder(root, &target.join(name))?;
        }
    }
    // The top-level JSON files the install reads and merges.
    vault_texts(root, &source, Some(&links))?;
    Ok(())
}

/// Installs the staged config as [`update_config`] does, and pushes each
/// notice onto `notices` as it is emitted.
fn updated(
    git: &Git,
    root: &Path,
    offline: Option<&OsStr>,
    env: &[(OsString, OsString)],
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<String>, ConfigError> {
    let offline = is_offline(offline)?;
    let mut warnings = Vec::new();
    // Restore the root's marker before anything else: the notice says so,
    // and the warnings mean a setup left unfinished.
    notices.extend(sweep::ensure_settings(git, root, Asked::NotYet, context)?);
    seed_template(root, context)?;
    let staged = root.join(STAGED);
    let vault = root.join(VAULT);
    filesystem::make_folder(&vault)?;
    // Copy each staged plugin's settings, then download its pinned code.
    let plugins = staged.join("plugins");
    if fs::metadata(&plugins).is_ok_and(|metadata| metadata.is_dir()) {
        for name in sorted_names(&plugins)? {
            let source = plugins.join(&name);
            if !fs::metadata(&source).is_ok_and(|metadata| metadata.is_dir()) {
                continue;
            }
            let target = vault.join("plugins").join(&name);
            copy_tree(root, &source, &target, context)?;
            let pinned = DOWNLOADED
                .iter()
                .find(|pinned| OsStr::new(pinned.id) == name.as_os_str());
            if let Some(pinned) = pinned {
                if offline {
                    warnings.push(format!(
                        "Skipped {} download ({OFFLINE_MODE}). Re-run `wiki config` online to \
                        finish setup.",
                        pinned.id
                    ));
                } else if let Some(warning) = download(pinned, &target, env, context)? {
                    warnings.push(warning);
                }
            }
        }
    }
    // Write each bundled plugin, by name and whole.
    for id in BUNDLED {
        let target = vault.join("plugins").join(id);
        filesystem::make_folders(&target)?;
        for name in BUNDLED_ASSETS {
            let path = format!("{id}/{name}");
            let file = asset::PLUGINS
                .get_file(&path)
                .expect("each bundled plugin should hold its assets");
            filesystem::write_atomic(&target.join(name), file.contents(), context)?;
        }
    }
    // Write or merge each top-level JSON file of the staged config, each
    // read and merged before any is written. The check has refused each
    // symlink git tracks, so the install follows every link.
    for (path, bytes) in vault_texts(root, &StagedConfig::Folder(&staged), None)? {
        filesystem::write_atomic(&path, &bytes, context)?;
    }
    Ok(warnings)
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
/// Returns [`ConfigError::Git`] where git cannot be started for a reason
/// other than a missing file (see [`Git::run`]) or where a pipe fails, and
/// [`ConfigError::Interrupted`] where `context` asks the run to stop.
fn index_links(git: &Git, folder: &Path, context: Context<'_>) -> Result<IndexLinks, ConfigError> {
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

/// Returns the text of each top-level file of the vault of the wiki at
/// `root` that the install writes, in the order it writes them, as v1's
/// `_plan_vault` does: each top-level `.json` file of the staged config is
/// written into the vault where it holds none, and merged into the vault's
/// own where it does ([`merge_settings`]); the bundled plugins are then
/// enabled, and each key of `app.json` the vault holds no value for is
/// seeded. A later step reads the text an earlier one planned, so every file
/// is read and merged before the install writes one. Where `links` holds the
/// check's listings, a file it reads that is a symlink git tracks, or cannot
/// tell of, is refused before the read ([`refuse_link`]); the install passes
/// none, and follows every link, as its check has refused those.
///
/// # Errors
///
/// Returns the failure v1 raises first: a staged file that is such a
/// symlink, cannot be read, is not UTF-8 or does not read as JSON, a vault
/// file that is such a symlink, cannot be read, is not UTF-8 or does not
/// read as JSON, and two values that do not merge.
fn vault_texts(
    root: &Path,
    staged: &StagedConfig<'_>,
    links: Option<&TrackedLinks<'_>>,
) -> Result<Vec<(PathBuf, Vec<u8>)>, ConfigError> {
    let vault = root.join(VAULT);
    let mut texts = Vec::new();
    // The targets whose planned text is a staged file's as it stands.
    let mut verbatim = Vec::new();
    for name in staged.json_names()? {
        let shown = name.to_string_lossy().into_owned();
        let bytes = staged.read(root, &name, links)?;
        let text = codec::read_text(&bytes).map_err(|error| ConfigError::MalformedJson {
            name: format!("{STAGED}/{shown}"),
            reason: invalid_utf8(error.start()),
        })?;
        let target = vault.join(&name);
        if fs::metadata(&target).is_err() {
            verbatim.push(target.clone());
            plan_text(&mut texts, target, text.into_owned().into_bytes());
            continue;
        }
        // The staged file is named where it breaks the grammar of JSON, as
        // v1 names a file whose `JSONDecodeError` it catches, and where it
        // passes a limit of the engine's, which v1 reads; v1 names no file
        // for an integer past its digit limit.
        let source = json::loads(&text).map_err(|error| match error {
            error @ LoadError::Digits(_) => ConfigError::StagedJson(error),
            error => ConfigError::MalformedJson {
                name: format!("{STAGED}/{shown}"),
                reason: error.to_string(),
            },
        })?;
        let existing = read_vault_json(root, &target, &texts, &verbatim, links)?;
        let merged = merge_settings(&existing, &source, &shown)?;
        plan_text(&mut texts, target, json_text(&merged));
    }
    // Enable the bundled plugins, which the staged list does not name.
    let target = vault.join("community-plugins.json");
    let existing = if is_planned(&texts, &target) || fs::metadata(&target).is_ok() {
        read_vault_json(root, &target, &texts, &verbatim, links)?
    } else {
        Value::List(Vec::new())
    };
    let bundled = Value::List(BUNDLED.map(|id| Value::Str(id.to_owned())).to_vec());
    let merged = merge_settings(&existing, &bundled, "community-plugins.json")?;
    plan_text(&mut texts, target, json_text(&merged));
    // Seed each key of app.json the vault holds no value for: a value the
    // user chose stands.
    let target = vault.join("app.json");
    let existing = if is_planned(&texts, &target) || fs::metadata(&target).is_ok() {
        read_vault_json(root, &target, &texts, &verbatim, links)?
    } else {
        Value::Dict(Vec::new())
    };
    let missing: Vec<(String, Value)> = APP_DEFAULTS
        .iter()
        .filter(|(key, _)| match &existing {
            Value::Dict(members) => !members.iter().any(|(held, _)| held == key),
            _ => true,
        })
        .map(|(key, value)| ((*key).to_owned(), Value::Str((*value).to_owned())))
        .collect();
    if !missing.is_empty() {
        let merged = merge_settings(&existing, &Value::Dict(missing), "app.json")?;
        plan_text(&mut texts, target, json_text(&merged));
    }
    Ok(texts)
}

/// Downloads the assets of the plugin `pinned` from its release into its
/// vault folder `target`, each checked against its digest, as v1 does: every
/// asset is fetched before any is written, so a failure leaves the files
/// that stood as they were. Returns the warning of a fetch that fails, of an
/// asset whose digest is not the pinned one, or of an asset that cannot be
/// written ([`install_assets`]).
///
/// # Errors
///
/// Returns [`ConfigError::Write`] where a written asset cannot take its
/// file's place, and [`ConfigError::Interrupted`] where `context` asks the
/// run to stop.
fn download(
    pinned: &Pinned,
    target: &Path,
    env: &[(OsString, OsString)],
    context: Context<'_>,
) -> Result<Option<String>, ConfigError> {
    let id = pinned.id;
    let mut fetched = Vec::new();
    for (name, digest_pinned) in pinned.assets {
        let url = pinned.url.replace("{asset}", name);
        let bytes = match fetch(&url, env, context)? {
            Ok(bytes) => bytes,
            Err(reason) => {
                return Ok(Some(format!(
                    "Could not download {id} ({reason}). Re-run `wiki config` to finish setup."
                )));
            }
        };
        let digest = hex(&Sha256::digest(&bytes));
        if digest != digest_pinned {
            return Ok(Some(format!(
                "Refused {id}: {name} digest {}... does not match the pinned release. The \
                published asset changed since it was pinned -- verify upstream before re-pinning.",
                &digest[..16]
            )));
        }
        fetched.push((target.join(name), bytes));
    }
    install_assets(id, &fetched, context)
}

/// Writes each fetched asset of the plugin `id` beside the file it
/// replaces, and only then puts each in its file's place, as v1 stages them,
/// so the assets stand as a pair from one release. Returns the warning of
/// an asset that cannot be written, as v1 words a failed download; the
/// files that stood are then left as they were.
///
/// # Errors
///
/// Returns [`ConfigError::Write`] where a written asset cannot take its
/// file's place, and [`ConfigError::Interrupted`] where `context` asks the
/// run to stop.
fn install_assets(
    id: &str,
    fetched: &[(PathBuf, Vec<u8>)],
    context: Context<'_>,
) -> Result<Option<String>, ConfigError> {
    let mut staged = Vec::new();
    for (path, bytes) in fetched {
        // An asset not yet placed is removed as it is dropped here.
        match filesystem::write_staged(path, bytes) {
            Ok(file) => staged.push(file),
            Err(error) => {
                return Ok(Some(format!(
                    "Could not download {id} ({error}). Re-run `wiki config` to finish setup."
                )));
            }
        }
    }
    for file in staged {
        file.replace(context)?;
    }
    Ok(None)
}

/// Fetches `url` with `curl` in the environment `env`, and returns its
/// bytes, or why the fetch failed: curl's own words, or why it could not
/// be started.
///
/// # Errors
///
/// Returns [`Interrupted`] where `context` asks the run to stop.
fn fetch(
    url: &str,
    env: &[(OsString, OsString)],
    context: Context<'_>,
) -> Result<Result<Vec<u8>, String>, Interrupted> {
    // `--disable` first keeps curl from reading a config file of the user's,
    // whose options could write the asset elsewhere or change its bytes.
    let args = [
        "--disable",
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--connect-timeout",
        TIMEOUT_SECONDS,
        "--speed-limit",
        "1",
        "--speed-time",
        TIMEOUT_SECONDS,
        "--",
        url,
    ];
    match child::run("curl", &args, env, None, context) {
        Ok(finished) if finished.status.success() => Ok(Ok(finished.stdout)),
        Ok(finished) => {
            let stderr = String::from_utf8_lossy(&finished.stderr);
            Ok(Err(text::strip(&stderr).to_owned()))
        }
        Err(RunChildError::Interrupted(interrupted)) => Err(interrupted),
        Err(error) => Ok(Err(error.to_string())),
    }
}

/// Writes the embedded folder `dir` at `path`, as v1's `copy_folder` copies
/// the package's template: `path` and each folder below it are made where
/// missing, and each file is written by [`filesystem::write_atomic`], so
/// each takes the mode an ordinary create gives it in its folder (the
/// umask, or the folder's default ACL). A dot-named entry is passed over.
fn write_template(dir: &Dir<'_>, path: &Path, context: Context<'_>) -> Result<(), ConfigError> {
    filesystem::make_folders(path)?;
    for entry in dir.entries() {
        let name = entry
            .path()
            .file_name()
            .expect("an entry of an embedded folder should have a name");
        if name.as_bytes().starts_with(b".") {
            continue;
        }
        let target = path.join(name);
        match entry {
            DirEntry::Dir(child) => write_template(child, &target, context)?,
            DirEntry::File(file) => filesystem::write_atomic(&target, file.contents(), context)?,
        }
    }
    Ok(())
}

/// Copies the folder `source` into `target`, both below `root`, as v1's
/// `copy_folder` does: `target` and each folder below it are made where
/// missing, and each file is written by [`filesystem::write_atomic`], so a
/// new file or folder takes the mode an ordinary create gives it and a file
/// that stands keeps its own. A dot-named entry is passed over
/// ([`sorted_names`]), and a file that is not regular is refused before it is
/// read ([`read_regular`]).
///
/// # Errors
///
/// Returns the failure of the first step that fails, and
/// [`ConfigError::Interrupted`] where `context` asks the run to stop.
fn copy_tree(
    root: &Path,
    source: &Path,
    target: &Path,
    context: Context<'_>,
) -> Result<(), ConfigError> {
    filesystem::make_folders(target)?;
    for name in sorted_names(source)? {
        let from = source.join(&name);
        let to = target.join(&name);
        if fs::metadata(&from).is_ok_and(|metadata| metadata.is_dir()) {
            copy_tree(root, &from, &to, context)?;
        } else {
            filesystem::write_atomic(&to, &read_regular(root, &from)?, context)?;
        }
    }
    Ok(())
}

/// Refuses what stops [`copy_tree`] of the folder `source` into `target`
/// part way: a path it writes of the wrong kind, or a file of `source` it
/// reads that is not a regular file or cannot be read; and a folder or file
/// of `source`, or a folder of `target`, that is a symlink git tracks or
/// cannot tell of ([`refuse_link`]).
fn refuse_copy_kinds(
    root: &Path,
    source: &Path,
    target: &Path,
    links: &TrackedLinks<'_>,
) -> Result<(), ConfigError> {
    refuse_link(root, source, links)?;
    refuse_not_folder(root, target, links)?;
    for name in sorted_names(source)? {
        let from = source.join(&name);
        let to = target.join(&name);
        if fs::metadata(&from).is_ok_and(|metadata| metadata.is_dir()) {
            refuse_copy_kinds(root, &from, &to, links)?;
        } else {
            refuse_unreadable(root, &from, links)?;
            refuse_folder(root, &to)?;
        }
    }
    Ok(())
}

/// Refuses a path of the wrong kind where the download of the plugin `name`
/// into its vault folder `target` writes, where `name` is a pinned plugin:
/// a folder in the vault, or one in `staged`, the plugin's staged folder,
/// that the copy makes in the vault.
fn refuse_download_kinds(
    root: &Path,
    name: &OsStr,
    target: &Path,
    staged: Option<&Path>,
) -> Result<(), ConfigError> {
    let Some(pinned) = DOWNLOADED
        .iter()
        .find(|pinned| OsStr::new(pinned.id) == name)
    else {
        return Ok(());
    };
    for (asset, _) in pinned.assets {
        refuse_folder(root, &target.join(asset))?;
        if let Some(staged) = staged {
            let from = staged.join(asset);
            if fs::metadata(&from).is_ok_and(|metadata| metadata.is_dir()) {
                return Err(ConfigError::IsFolder {
                    path: below(root, &from),
                });
            }
        }
    }
    Ok(())
}

/// Refuses the file `path` below `root`, a staged file the install copies,
/// where it is a symlink git tracks or cannot tell of ([`refuse_link`]), is
/// not a regular file or cannot be opened to be read. The open does not wait (`O_NONBLOCK`), as an open of a
/// FIFO waits for a writer.
fn refuse_unreadable(
    root: &Path,
    path: &Path,
    links: &TrackedLinks<'_>,
) -> Result<(), ConfigError> {
    refuse_link(root, path, links)?;
    let unreadable = |error: io::Error| ConfigError::Unreadable {
        path: below(root, path),
        reason: error
            .raw_os_error()
            .map_or_else(|| error.to_string(), codec::strerror),
    };
    if !fs::metadata(path).map_err(unreadable)?.is_file() {
        return Err(ConfigError::NotRegular {
            path: below(root, path),
        });
    }
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(unreadable)?;
    Ok(())
}

/// Refuses a path of the wrong kind where the embedded folder `dir`, a
/// plugin of the template, is copied into `target`, a folder that is a
/// symlink git tracks or cannot tell of among them ([`refuse_link`]), a
/// dot-named entry passed over as [`write_template`] passes one over.
fn refuse_template_kinds(
    root: &Path,
    dir: &Dir<'_>,
    target: &Path,
    links: &TrackedLinks<'_>,
) -> Result<(), ConfigError> {
    refuse_not_folder(root, target, links)?;
    for (name, entry) in visible(dir.entries()) {
        let to = target.join(name);
        match entry {
            DirEntry::Dir(child) => refuse_template_kinds(root, child, &to, links)?,
            DirEntry::File(_) => refuse_folder(root, &to)?,
        }
    }
    Ok(())
}

/// Returns each entry of `entries`, a folder of the template, with its
/// name, but for a dot-named one, which [`write_template`] passes over.
fn visible<'a>(entries: &'a [DirEntry<'a>]) -> impl Iterator<Item = (&'a OsStr, &'a DirEntry<'a>)> {
    entries.iter().filter_map(|entry| {
        let name = entry
            .path()
            .file_name()
            .expect("an entry of an embedded folder should have a name");
        (!name.as_bytes().starts_with(b".")).then_some((name, entry))
    })
}

/// Refuses the path `path` below `root`, a folder the install makes, where
/// something stands there that is not a folder, a broken link among them,
/// or a symlink to one that git tracks or cannot tell of ([`refuse_link`]).
fn refuse_not_folder(
    root: &Path,
    path: &Path,
    links: &TrackedLinks<'_>,
) -> Result<(), ConfigError> {
    let stands = fs::symlink_metadata(path).is_ok();
    if stands && !fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(ConfigError::NotFolder {
            path: below(root, path),
        });
    }
    refuse_link(root, path, links)
}

/// Refuses the path `path` below `root` where it is a symlink git tracks,
/// or one in a repository where git cannot tell ([`TrackedLinks::tracking`]).
fn refuse_link(root: &Path, path: &Path, links: &TrackedLinks<'_>) -> Result<(), ConfigError> {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if !metadata.is_symlink() {
        return Ok(());
    }
    match links.tracking(path, &metadata)? {
        Tracking::Untracked => Ok(()),
        Tracking::Tracked => Err(ConfigError::TrackedLink {
            path: below(root, path),
        }),
        Tracking::Unknown(failure) => Err(ConfigError::UncheckedLink {
            path: below(root, path),
            failure,
        }),
    }
}

/// Refuses the path `path` below `root`, a file the install writes, where a
/// folder of its own stands there: a written file replaces a symlink.
fn refuse_folder(root: &Path, path: &Path) -> Result<(), ConfigError> {
    if fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(ConfigError::IsFolder {
            path: below(root, path),
        });
    }
    Ok(())
}

/// Returns the path `path` below `root`.
fn below(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root)
        .expect("a path the install makes should lie below the root")
        .to_path_buf()
}

/// Reads the file `path` of the staged config or the vault of the wiki at
/// `root`, as v1 reads one through its `open_regular`: the open does not wait
/// (`O_NONBLOCK`), as an open of a FIFO waits for a writer, and the file is
/// judged on the open handle, which no later swap of its name changes, or
/// as a socket where the open fails as a socket's does. `O_NONBLOCK`
/// changes no read of a regular file, so the flag stays.
///
/// # Errors
///
/// Returns [`ConfigError::NotFile`] for a file that is not regular, which
/// names it below `root`, and [`ConfigError::Io`] where the file cannot be
/// opened or read.
fn read_regular(root: &Path, path: &Path) -> Result<Vec<u8>, ConfigError> {
    let not_file = || ConfigError::NotFile {
        path: below(root, path),
    };
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path);
    let mut file = match opened {
        Ok(file) => file,
        // A socket is never opened: its open fails, with `ENXIO` on Linux and
        // `EOPNOTSUPP` on macOS.
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENXIO | libc::EOPNOTSUPP)) => {
            return Err(not_file());
        }
        Err(error) => return Err(naming(path)(error)),
    };
    let metadata = file.metadata().map_err(naming(path))?;
    if !metadata.file_type().is_file() {
        return Err(not_file());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(naming(path))?;
    Ok(bytes)
}

/// Returns the names in the folder `folder` of the staged config, in the
/// order of their code points, as Python sorts a folder's paths, but for a
/// dot-named one: macOS keeps a `._<name>` AppleDouble file beside each
/// file on an exFAT or SMB volume, and it is no part of the config.
fn sorted_names(folder: &Path) -> Result<Vec<OsString>, ConfigError> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder).map_err(naming(folder))? {
        let name = entry.map_err(naming(folder))?.file_name();
        if !name.as_bytes().starts_with(b".") {
            names.push(name);
        }
    }
    names.sort_by(|first, second| {
        codec::decode_surrogateescape(first.as_bytes())
            .cmp(codec::decode_surrogateescape(second.as_bytes()))
    });
    Ok(names)
}

/// Reads the JSON file `path` of the vault of the wiki at `root`, as v1's
/// `_read_vault_json` does: the text an earlier step of the install planned
/// for it in `texts`, where there is one, or else the file's. For a path in
/// `verbatim`, that text is a staged file's as it stands, and the staged
/// file is named.
///
/// # Errors
///
/// Returns [`ConfigError::TrackedLink`] and [`ConfigError::UncheckedLink`]
/// for a file it reads that is a symlink git tracks or cannot tell of, as
/// `links` finds, [`ConfigError::NotFile`] for a file that is not
/// regular, [`ConfigError::Io`] where it cannot be read, and
/// [`ConfigError::MalformedJson`], which names it, where it is not UTF-8
/// or does not read as JSON.
fn read_vault_json(
    root: &Path,
    path: &Path,
    texts: &[(PathBuf, Vec<u8>)],
    verbatim: &[PathBuf],
    links: Option<&TrackedLinks<'_>>,
) -> Result<Value, ConfigError> {
    let folder = if verbatim.iter().any(|staged| staged == path) {
        STAGED
    } else {
        VAULT
    };
    let name = format!(
        "{folder}/{}",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    let bytes = match texts.iter().find(|(planned, _)| planned == path) {
        Some((_, bytes)) => bytes.clone(),
        None => {
            if let Some(links) = links {
                refuse_link(root, path, links)?;
            }
            read_regular(root, path)?
        }
    };
    let text = codec::read_text(&bytes).map_err(|error| ConfigError::MalformedJson {
        name: name.clone(),
        reason: invalid_utf8(error.start()),
    })?;
    json::loads(&text).map_err(|error| ConfigError::MalformedJson {
        name,
        reason: error.to_string(),
    })
}

/// Returns `value` as v1 writes a merged file: Python's JSON text indented
/// by two spaces, and a line break.
fn json_text(value: &Value) -> Vec<u8> {
    let mut text = json::dumps(
        value,
        DumpOptions {
            indent: Some(2),
            ..DumpOptions::default()
        },
    );
    text.push('\n');
    text.into_bytes()
}

/// Plans `bytes` as the text of the file `path` in `texts`: in the place of
/// the text planned for it before, where there is one, and else last.
fn plan_text(texts: &mut Vec<(PathBuf, Vec<u8>)>, path: PathBuf, bytes: Vec<u8>) {
    match texts.iter_mut().find(|(planned, _)| *planned == path) {
        Some((_, planned)) => *planned = bytes,
        None => texts.push((path, bytes)),
    }
}

/// Returns whether `texts` plans a text for the file `path`.
fn is_planned(texts: &[(PathBuf, Vec<u8>)], path: &Path) -> bool {
    texts.iter().any(|(planned, _)| planned == path)
}

/// Merges the object `source` into `target`, as v1's `wiki.util.dict.merge`
/// does: a key both hold whose values are both objects is merged in turn,
/// and any other key of `source` takes its value, in its place where
/// `target` holds it and last where it does not.
fn merge_objects(target: &[(String, Value)], source: &[(String, Value)]) -> Vec<(String, Value)> {
    let mut merged = target.to_vec();
    for (key, value) in source {
        match merged.iter_mut().find(|(held, _)| held == key) {
            Some((_, Value::Dict(held))) if matches!(value, Value::Dict(_)) => {
                let Value::Dict(members) = value else {
                    unreachable!("the value is an object")
                };
                *held = merge_objects(held, members);
            }
            Some((_, held)) => *held = value.clone(),
            None => merged.push((key.clone(), value.clone())),
        }
    }
    merged
}

/// Returns whether Python's `in` holds `first` and `second` equal: numbers
/// by their value, whatever their type, `True` and `False` among them, and
/// an object by its keys and their values, in any order.
///
/// `in`, and `==` of a list or a dict, take an object as equal to itself
/// before they compare values, and every NaN `json.loads` reads is the one
/// object, so two NaN are equal here, at any depth.
fn python_eq(first: &Value, second: &Value) -> bool {
    match (first, second) {
        (Value::Null, Value::Null) => true,
        (Value::Str(first), Value::Str(second)) => first == second,
        (Value::List(first), Value::List(second)) => {
            (first.len() == second.len())
                && first
                    .iter()
                    .zip(second)
                    .all(|(first, second)| python_eq(first, second))
        }
        (Value::Dict(first), Value::Dict(second)) => {
            (first.len() == second.len())
                && first.iter().all(|(key, value)| {
                    second
                        .iter()
                        .any(|(other, held)| (other == key) && python_eq(value, held))
                })
        }
        _ => match (number(first), number(second)) {
            (Some(Number::Fraction(first)), Some(Number::Fraction(second))) => {
                (first == second) || (first.is_nan() && second.is_nan())
            }
            (Some(first), Some(second)) => first == second,
            _ => false,
        },
    }
}

/// A number as Python compares one: an integer by its decimal text, and a
/// float by its value where it holds a fraction or is no finite number.
#[derive(Debug, PartialEq)]
enum Number {
    Integer(String),
    Fraction(f64),
}

/// Returns the number `value` holds, where it holds one, `True` and `False`
/// as 1 and 0.
fn number(value: &Value) -> Option<Number> {
    match value {
        Value::Bool(value) => Some(Number::Integer(u8::from(*value).to_string())),
        Value::Int(int) => Some(Number::Integer(int.as_str().to_owned())),
        // A float with no fraction is the integer it writes in full, and
        // `-0.0` is 0.
        Value::Float(value) if *value == 0.0 => Some(Number::Integer("0".to_owned())),
        Value::Float(value) if value.is_finite() && (value.fract() == 0.0) => {
            Some(Number::Integer(format!("{value:.0}")))
        }
        Value::Float(value) => Some(Number::Fraction(*value)),
        _ => None,
    }
}

/// Returns the name Python gives the type of `value`.
fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Int(_) => "int",
        Value::Float(_) => "float",
        Value::Str(_) => "str",
        Value::List(_) => "list",
        Value::Dict(_) => "dict",
    }
}

/// Returns the code points of `bytes`, which are not UTF-8, as Python's
/// `strip` and then `lower` leave the text `os.environ` reads from them.
///
/// A byte that does not decode is a lone surrogate, which is no white space
/// and no cased letter: the white space before the first such byte and after
/// the last is stripped, and each run of text between them lowers by
/// itself, as `lower` reads a capital sigma's neighbors no further.
fn stripped_lower(bytes: &[u8]) -> Vec<u32> {
    let chunks: Vec<_> = bytes.utf8_chunks().collect();
    let mut points = Vec::new();
    for (at, chunk) in chunks.iter().enumerate() {
        let mut valid = chunk.valid();
        if at == 0 {
            valid = text::lstrip(valid);
        }
        if (at == chunks.len() - 1) && chunk.invalid().is_empty() {
            valid = text::rstrip(valid);
        }
        points.extend(text::lower(valid).chars().map(u32::from));
        points.extend(chunk.invalid().iter().map(|&byte| 0xDC00 + u32::from(byte)));
    }
    points
}

/// Returns v1's phrase for bytes that are not UTF-8, from the first byte
/// that is not.
fn invalid_utf8(start: usize) -> String {
    format!("not valid UTF-8 at byte {start}")
}

/// Returns the lowercase hexadecimal text of `bytes`.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Returns the function that makes a call's error the failure of a call
/// that names `path`.
fn naming(path: &Path) -> impl FnOnce(io::Error) -> ConfigError {
    |error| ConfigError::Io {
        path: path.to_path_buf(),
        error,
    }
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::atomic::AtomicBool;

    use include_dir::File;
    use tempfile::TempDir;

    use super::*;

    /// Checks that the template is written whole but for a dot-named entry,
    /// such as the `.DS_Store` a build machine's folder can hold, as v1
    /// passes one over in the package's folder.
    #[test]
    fn a_dot_named_entry_of_the_template_is_passed_over() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let staged = top.path().join("obsidian");
        static TEMPLATE: Dir<'_> = Dir::new(
            "obsidian",
            &[
                DirEntry::File(File::new("obsidian/.DS_Store", b"\x00")),
                DirEntry::File(File::new("obsidian/app.json", b"{}")),
                DirEntry::Dir(Dir::new(
                    "obsidian/plugins",
                    &[DirEntry::File(File::new("obsidian/plugins/._x", b"\x00"))],
                )),
            ],
        );
        write_template(&TEMPLATE, &staged, Context::new(&AtomicBool::new(false)))?;
        let mut written: Vec<PathBuf> = Vec::new();
        for folder in [&staged, &staged.join("plugins")] {
            for entry in fs::read_dir(folder)? {
                written.push(entry?.path());
            }
        }
        written.sort();
        assert_eq!(written, [staged.join("app.json"), staged.join("plugins")]);
        Ok(())
    }

    /// Checks that each path the copy of a staged plugin writes is checked,
    /// below its folders too, and a file beside the plugins or a dot-named
    /// entry, which the copy passes over, is not.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the staged config and the vault it checks"
    )]
    fn a_staged_plugin_is_checked_where_its_copy_writes() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let root = top.path();
        let staged = root.join(STAGED).join("plugins");
        fs::create_dir_all(staged.join("p/sub"))?;
        fs::create_dir_all(staged.join(".hidden"))?;
        fs::write(staged.join("p/data.json"), "{}")?;
        fs::write(staged.join("p/sub/x.json"), "{}")?;
        fs::write(staged.join("p/.x.json"), "{}")?;
        fs::write(staged.join("note.txt"), "")?;
        let vault = root.join(VAULT).join("plugins");
        for path in ["note.txt", ".hidden", "p/.x.json/y"] {
            fs::create_dir_all(vault.join(path))?;
        }
        let git = Git::new([(OsString::from("PATH"), OsString::from("/nonexistent"))]);
        let running = AtomicBool::new(false);
        let check = || check_vault(&git, root, None, Context::new(&running));
        check()?;
        fs::create_dir_all(vault.join("p/sub/x.json"))?;
        let refused = check().map_err(|error| error.to_string());
        let shown =
            "Cannot install the Obsidian config: .obsidian/plugins/p/sub/x.json is a folder.";
        assert_eq!(refused, Err(shown.to_owned()));
        fs::remove_dir_all(vault.join("p/sub"))?;
        fs::write(vault.join("p/sub"), "")?;
        let refused = check().map_err(|error| error.to_string());
        let shown = "Cannot install the Obsidian config: .obsidian/plugins/p/sub is not a folder.";
        assert_eq!(refused, Err(shown.to_owned()));
        Ok(())
    }

    /// Checks that each path the copy of a plugin of the template writes is
    /// checked, below its folders too, but for a dot-named entry, which
    /// [`write_template`] passes over.
    #[test]
    fn a_plugin_of_the_template_is_checked_where_its_copy_writes() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let root = top.path();
        static PLUGIN: Dir<'_> = Dir::new(
            "plugins/p",
            &[
                DirEntry::File(File::new("plugins/p/.DS_Store", b"\x00")),
                DirEntry::Dir(Dir::new(
                    "plugins/p/sub",
                    &[DirEntry::File(File::new("plugins/p/sub/x.json", b"{}"))],
                )),
            ],
        );
        let target = root.join("p");
        fs::create_dir_all(target.join(".DS_Store"))?;
        let git = Git::new([(OsString::from("PATH"), OsString::from("/nonexistent"))]);
        let running = AtomicBool::new(false);
        let links = TrackedLinks::new(&git, Context::new(&running));
        refuse_template_kinds(root, &PLUGIN, &target, &links)?;
        fs::create_dir_all(target.join("sub/x.json"))?;
        let refused = refuse_template_kinds(root, &PLUGIN, &target, &links);
        assert!(
            matches!(&refused, Err(ConfigError::IsFolder { path }) if path == Path::new("p/sub/x.json")),
            "{refused:?}"
        );
        Ok(())
    }

    /// Checks that an interrupt from the settings restore, from a write or
    /// from git becomes the run's own, and that any other failure keeps its
    /// own variant.
    #[test]
    fn an_interrupt_from_any_step_is_the_runs_own() {
        let stopped = [
            ConfigError::from(SweepError::Interrupted(Interrupted)),
            ConfigError::from(WriteAtomicError::Interrupted(Interrupted)),
            ConfigError::from(RunChildError::Interrupted(Interrupted)),
        ];
        for error in stopped {
            assert!(matches!(error, ConfigError::Interrupted(_)), "{error:?}");
        }
        assert!(matches!(
            ConfigError::from(SweepError::LegacyLayout),
            ConfigError::Settings(_)
        ));
        let failed = WriteAtomicError::Write {
            error: io::Error::other("no room"),
        };
        assert!(matches!(ConfigError::from(failed), ConfigError::Write(_)));
        let broken = RunChildError::Io(io::Error::other("broken pipe"));
        assert!(matches!(ConfigError::from(broken), ConfigError::Git(_)));
    }

    /// Checks that a download whose assets match their digests places both,
    /// fetching each from its own URL, under the mode a new file takes, and
    /// that a run asked to stop while curl runs stops with nothing placed.
    #[test]
    #[expect(clippy::disallowed_methods, reason = "the test writes a stand-in curl")]
    fn a_download_that_matches_its_digests_places_both_assets() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let bin = top.path().join("bin");
        let plugin = top.path().join("plugin");
        fs::create_dir(&bin)?;
        fs::create_dir(&plugin)?;
        let curl = bin.join("curl");
        let script = "#!/bin/sh\ncase \"$*\" in *main.js) printf code;; *) printf '{}';; esac\n";
        fs::write(&curl, script)?;
        fs::set_permissions(&curl, Permissions::from_mode(0o755))?;
        // The digests of `code` and of `{}`.
        let pinned = Pinned {
            id: "plugin",
            url: "https://example.invalid/{asset}",
            assets: [
                (
                    "main.js",
                    "5694d08a2e53ffcae0c3103e5ad6f6076abd960eb1f8a56577040bc1028f702b",
                ),
                (
                    "manifest.json",
                    "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a",
                ),
            ],
        };
        let env = [(OsString::from("PATH"), bin.clone().into_os_string())];
        let interrupted = AtomicBool::new(false);
        let downloaded = download(&pinned, &plugin, &env, Context::new(&interrupted))?;
        assert_eq!(downloaded, None);
        assert_eq!(fs::read(plugin.join("main.js"))?, b"code");
        assert_eq!(fs::read(plugin.join("manifest.json"))?, b"{}");
        // A file's mode is the one a new file takes, which the umask decides.
        let made = top.path().join("new");
        fs::File::create(&made)?;
        let new = fs::metadata(&made)?.permissions().mode() & 0o777;
        for name in ["main.js", "manifest.json"] {
            let mode = fs::metadata(plugin.join(name))?.permissions().mode() & 0o777;
            assert_eq!(mode, new, "{name}");
        }
        // The run is asked to stop while curl runs.
        fs::write(&curl, "#!/bin/sh\nsleep 5\n")?;
        let interrupted = AtomicBool::new(true);
        let stopped = download(
            &pinned,
            &top.path().join("none"),
            &env,
            Context::new(&interrupted),
        );
        assert!(
            matches!(stopped, Err(ConfigError::Interrupted(_))),
            "{stopped:?}"
        );
        Ok(())
    }

    /// Checks that a fetch reads no config file of the user's: a `.curlrc`
    /// in `HOME` that sets `remote-name` writes the asset into a folder of
    /// its own and leaves curl's output empty where curl reads it.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the asset it serves and the user's curl config"
    )]
    fn a_fetch_reads_no_curl_config_of_the_users() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let asset = top.path().join("main.js");
        fs::write(&asset, "the release\n")?;
        let home = top.path().join("home");
        let written = top.path().join("written");
        fs::create_dir(&home)?;
        fs::create_dir(&written)?;
        let config = format!("remote-name\noutput-dir = \"{}\"\n", written.display());
        fs::write(home.join(".curlrc"), config)?;
        let env = [
            (OsString::from("PATH"), OsString::from("/usr/bin:/bin")),
            (OsString::from("HOME"), home.into_os_string()),
        ];
        let url = format!("file://{}", asset.display());
        let interrupted = AtomicBool::new(false);
        let fetched = fetch(&url, &env, Context::new(&interrupted))?;
        assert_eq!(fetched.as_deref(), Ok(&b"the release\n"[..]));
        assert_eq!(fs::read_dir(&written)?.count(), 0);
        Ok(())
    }

    /// Checks that an asset that cannot be written is the warning of a
    /// failed download, and that the assets that stood are left as they
    /// were, with no temporary file beside them.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the assets that stand before the install"
    )]
    fn an_asset_that_cannot_be_written_leaves_the_pair_that_stood() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let plugin = top.path().join("plugin");
        fs::create_dir(&plugin)?;
        fs::write(plugin.join("main.js"), "old code\n")?;
        fs::write(plugin.join("manifest.json"), "{}\n")?;
        let fetched = [
            (plugin.join("main.js"), b"new code\n".to_vec()),
            (plugin.join("manifest.json"), b"{\"v\": 2}\n".to_vec()),
        ];
        fs::set_permissions(&plugin, Permissions::from_mode(0o555))?;
        let interrupted = AtomicBool::new(false);
        let installed = install_assets("plugin", &fetched, Context::new(&interrupted));
        fs::set_permissions(&plugin, Permissions::from_mode(0o755))?;
        let warning = installed?.expect("an unwritable folder should be warned of");
        assert!(
            warning.starts_with("Could not download plugin ([Errno 13] Permission denied: "),
            "{warning}"
        );
        assert_eq!(fs::read(plugin.join("main.js"))?, b"old code\n");
        assert_eq!(fs::read(plugin.join("manifest.json"))?, b"{}\n");
        assert_eq!(fs::read_dir(&plugin)?.count(), 2);
        // Where both can be written, both are placed.
        let installed = install_assets("plugin", &fetched, Context::new(&interrupted));
        assert_eq!(installed?, None);
        assert_eq!(fs::read(plugin.join("main.js"))?, b"new code\n");
        assert_eq!(fs::read(plugin.join("manifest.json"))?, b"{\"v\": 2}\n");
        assert_eq!(fs::read_dir(&plugin)?.count(), 2);
        Ok(())
    }
}
