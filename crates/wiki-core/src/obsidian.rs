//! The Obsidian integration, v1's `Wiki.update_config` and
//! `wiki/core/_obsidian.py`: the staged `.wiki/obsidian/` config, seeded from
//! the bundled template, installed into the vault's `.obsidian/`, with the
//! pinned plugin code downloaded and the bundled plugin copied and enabled.
//!
//! Every file a run writes is v1's, byte for byte and mode for mode. A plugin
//! download runs `curl`, so a machine without it finishes setup as one
//! offline does, with a warning that says to run the command again.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::fs::OpenOptions;
use std::io;
use std::io::Read as _;
use std::os::unix;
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
use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::filesystem;
use crate::filesystem::MakeFoldersError;
use crate::filesystem::WriteAtomicError;
use crate::git::Git;
use crate::notice::Notice;
use crate::path_error::PathError;
use crate::run::Run;
use crate::settings::WIKI_DIR;
use crate::sweep;
use crate::sweep::Asked;
use crate::sweep::SweepError;
use crate::tracked::TrackedLinks;
use crate::tracked::Tracking;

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
        folders: &mut PluginFolders,
    ) -> Result<(), ConfigError> {
        match self {
            Self::Folder(folder) => {
                // Copying one plugin can supply a dangling link's target.
                // Never skip a link that the copy could later follow.
                let is_folder = |path: &Path| -> Result<bool, ConfigError> {
                    refuse_link(root, path, links)?;
                    match fs::metadata(path) {
                        Ok(metadata) => Ok(metadata.is_dir()),
                        Err(error)
                            if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() =>
                        {
                            Ok(false)
                        }
                        Err(error) => Err(naming(path)(error)),
                    }
                };
                folders.record_source(root, folder)?;
                let source = folder.join("plugins");
                if !is_folder(&source)? {
                    return Ok(());
                }
                folders.record_source(root, &source)?;
                for name in sorted_names(&source)? {
                    let from = source.join(&name);
                    if is_folder(&from)? {
                        let target = plugins.join(&name);
                        refuse_copy_kinds(root, &from, &target, links, folders)?;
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
                        refuse_template_kinds(root, child, &target, links, folders)?;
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
    #[error("Cannot read {} (not a regular file).", path::diagnostic(.path))]
    NotFile {
        /// The file, below the root.
        path: PathBuf,
    },
    /// A file of a staged plugin the install copies is not a regular file,
    /// found before the install writes.
    #[error(
        "Cannot install the Obsidian config: {} is not a regular file.",
        path::diagnostic(.path)
    )]
    NotRegular {
        /// The file, below the root.
        path: PathBuf,
    },
    /// A file of a staged plugin the install copies cannot be read, found
    /// before the install writes.
    #[error(
        "Cannot install the Obsidian config: {} cannot be read ({reason}).",
        path::diagnostic(.path)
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
        path::diagnostic(.path)
    )]
    NotFolder {
        /// The folder, below the root.
        path: PathBuf,
    },
    /// Copying a plugin could add unchecked entries to a staged folder.
    #[error(
        "Cannot install the Obsidian config: {} is also a folder the install writes in.",
        path::diagnostic(.path)
    )]
    Overlap {
        /// The staged folder, below the root.
        path: PathBuf,
    },
    /// Two distinct vault paths would write into the same directory.
    #[error(
        "Cannot install the Obsidian config: {} and {} are the same folder.",
        path::diagnostic(.first), path::diagnostic(.second)
    )]
    SharedTarget {
        /// The first vault folder, below the root.
        first: PathBuf,
        /// Its alias, below the root.
        second: PathBuf,
    },
    /// A file the install writes stands as a folder.
    #[error("Cannot install the Obsidian config: {} is a folder.", path::diagnostic(.path))]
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
        path::diagnostic(.path)
    )]
    TrackedLink {
        /// The link, relative to the root if it lies below it.
        path: PathBuf,
    },
    /// A folder the install writes in, or a file or folder it reads, is a
    /// symlink below a `.git` where git is missing or fails, so git cannot
    /// tell whether it tracks the link.
    #[error(
        "Cannot install the Obsidian config: {} is a symlink, and git could not tell whether it \
        is tracked ({failure}).",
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
    /// A file cannot be written.
    #[error(transparent)]
    Write(WriteAtomicError),
    /// A file of the staged config holds an integer past Python's digit
    /// limit, which v1 names no file for.
    #[error("{0}")]
    StagedJson(LoadError),
    /// A staged or installed file is not UTF-8 or does not parse as JSON.
    #[error("Malformed JSON in {}: {reason}", path::diagnostic(.name))]
    MalformedJson {
        /// The file, below the root.
        name: PathBuf,
        /// Why it does not read.
        reason: String,
    },
    /// The staged value and the vault's are of kinds that do not merge, as
    /// Python's `TypeError` names them.
    #[error("Cannot merge {source_kind} into {target_kind}: {}", path::diagnostic(.name))]
    Merge {
        /// The kind of the staged value.
        source_kind: &'static str,
        /// The kind of the vault's value.
        target_kind: &'static str,
        /// The vault's file, below the root.
        name: PathBuf,
    },
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

impl From<PathError> for ConfigError {
    fn from(error: PathError) -> Self {
        Self::Io {
            path: error.path,
            error: error.source,
        }
    }
}

from_interruptible!(ConfigError, SweepError, Settings);
from_interruptible!(ConfigError, RunChildError, Git);
from_interruptible!(ConfigError, WriteAtomicError, Write);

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
pub fn merge_settings(
    target: &Value,
    source: &Value,
    name: impl AsRef<OsStr>,
) -> Result<Value, ConfigError> {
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
            name: Path::new(VAULT).join(name.as_ref()),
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
/// link is replaced, never followed. `links` keeps each repository's links
/// for the run, which the check of the links on the run's way to the wiki
/// shares ([`refuse_linked_wiki`](crate::tracked::refuse_linked_wiki)).
///
/// # Errors
///
/// Returns [`ConfigError::Offline`] for a value of `OFFLINE_MODE` other than
/// `true` or `false`, [`ConfigError::Git`] where git cannot be run,
/// [`ConfigError::NotFolder`] and [`ConfigError::IsFolder`] for a path of
/// the wrong kind, [`ConfigError::Overlap`] for a staged folder the install
/// writes in, [`ConfigError::SharedTarget`] for two names of one destination,
/// [`ConfigError::TrackedLink`] for a symlink git tracks,
/// [`ConfigError::UncheckedLink`] for one git cannot tell of,
/// [`ConfigError::NotRegular`] and [`ConfigError::Unreadable`] for a staged
/// plugin's file the copy cannot read, the failure [`update_config`] returns
/// for a file it reads or merges, or a folder of the staged config it lists,
/// and [`ConfigError::Interrupted`] where the run is asked to stop.
pub fn check_vault(
    root: &Path,
    offline: Option<&OsStr>,
    links: &TrackedLinks<'_>,
) -> Result<(), ConfigError> {
    let online = !is_offline(offline)?;
    let staged = root.join(STAGED);
    let vault = root.join(VAULT);
    let plugins = vault.join("plugins");
    // The folders the install makes, then the files it writes in each
    // plugin's folder, in the order it makes them.
    refuse_link(root, &root.join(WIKI_DIR), links)?;
    refuse_not_folder(root, &staged, links)?;
    let source = if fs::metadata(&staged).is_ok() {
        StagedConfig::Folder(&staged)
    } else {
        StagedConfig::Template
    };
    refuse_not_folder(root, &vault, links)?;
    refuse_not_folder(root, &plugins, links)?;
    // The vault and bundled plugins are written even when the staged
    // config holds no plugins of its own.
    let mut folders = PluginFolders::default();
    folders.record_target(root, &vault)?;
    folders.record_target(root, &plugins)?;
    source.refuse_plugin_kinds(root, &plugins, online, links, &mut folders)?;
    // Even offline, a staged plugin under another name must not write
    // through an alias into an installed release.
    for plugin in DOWNLOADED {
        folders.record_target(root, &plugins.join(plugin.id))?;
    }
    for id in BUNDLED {
        let target = plugins.join(id);
        refuse_not_folder(root, &target, links)?;
        folders.record_target(root, &target)?;
        let staged = staged.join("plugins").join(id);
        for name in BUNDLED_ASSETS {
            refuse_asset_folder(root, &target, Some(&staged), name)?;
        }
    }
    folders.refuse_overlap()?;
    // The top-level JSON files the install reads and merges.
    vault_texts(root, &source, Some(links))?;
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
            let pinned = DOWNLOADED
                .iter()
                .find(|pinned| OsStr::new(pinned.id) == name.as_os_str());
            // Only verified downloads and bundled code may replace a managed
            // plugin's release, even when a staged copy includes those files.
            let reserved = if BUNDLED.iter().any(|id| OsStr::new(id) == name.as_os_str()) {
                Some(BUNDLED_ASSETS)
            } else {
                pinned.map(|plugin| plugin.assets.map(|(name, _)| name))
            };
            copy_tree(root, &source, &target, reserved, context)?;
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
        let [code, manifest] = BUNDLED_ASSETS.map(|name| {
            let path = format!("{id}/{name}");
            let file = asset::PLUGINS
                .get_file(&path)
                .expect("each bundled plugin should hold its assets");
            filesystem::write_staged(&target.join(name), file.contents())
        });
        publish_assets(&target.join(BUNDLED_ASSETS[0]), code?, manifest?, context)?;
    }
    // Write or merge each top-level JSON file of the staged config, each
    // read and merged before any is written. The check has refused each
    // symlink git tracks, so the install follows every link.
    for (path, bytes) in vault_texts(root, &StagedConfig::Folder(&staged), None)? {
        filesystem::write_atomic(&path, &bytes, context)?;
    }
    Ok(warnings)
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
    // Check each link before reading the file or judging it absent.
    let exists = |path: &Path| -> Result<bool, ConfigError> {
        if let Some(links) = links {
            refuse_link(root, path, links)?;
        }
        // An unreadable link is not a missing file. In particular, a plugin
        // copy can make a dangling settings link readable after this check.
        match fs::metadata(path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
                Ok(false)
            }
            Err(error) => Err(naming(path)(error)),
        }
    };
    let mut texts = Vec::new();
    for name in staged.json_names()? {
        let bytes = staged.read(root, &name, links)?;
        let text = codec::read_text(&bytes).map_err(|error| ConfigError::MalformedJson {
            name: Path::new(STAGED).join(&name),
            reason: invalid_utf8(error.start()),
        })?;
        // Validate every staged file, even one copied into an empty vault.
        let source = json::strict_loads(&text).map_err(|error| {
            // Keep the staged file's integer digit-limit diagnostic.
            if error == json::StrictLoadError::TooLarge
                && let Err(error @ LoadError::Digits(_)) = json::loads(&text)
            {
                return ConfigError::StagedJson(error);
            }
            ConfigError::MalformedJson {
                name: Path::new(STAGED).join(&name),
                reason: error.to_string(),
            }
        })?;
        // Plan a staged file and its defaults under one name when both
        // spellings address the same vault entry, even on a first install.
        let mut target = vault.join(&name);
        for managed in ["community-plugins.json", "app.json"] {
            if name != managed
                && name.as_bytes().eq_ignore_ascii_case(managed.as_bytes())
                && vault_folds_case(root, &vault)
            {
                target = vault.join(managed);
            }
        }
        if !exists(&target)? && !is_planned(&texts, &target) {
            plan_text(&mut texts, target, text.into_owned().into_bytes());
            continue;
        }
        let existing = read_vault_json(root, &target, &texts)?;
        let merged = merge_settings(&existing, &source, &name)?;
        plan_text(&mut texts, target, json_text(&merged));
    }
    // Enable the bundled plugins, which the staged list does not name.
    let target = vault.join("community-plugins.json");
    let existing = if is_planned(&texts, &target) || exists(&target)? {
        read_vault_json(root, &target, &texts)?
    } else {
        Value::List(Vec::new())
    };
    let bundled = Value::List(BUNDLED.map(|id| Value::Str(id.to_owned())).to_vec());
    let merged = merge_settings(&existing, &bundled, "community-plugins.json")?;
    plan_text(&mut texts, target, json_text(&merged));
    // Seed each key of app.json the vault holds no value for: a value the
    // user chose stands.
    let target = vault.join("app.json");
    let existing = if is_planned(&texts, &target) || exists(&target)? {
        read_vault_json(root, &target, &texts)?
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

/// Check a real entry on the destination volume without writing a probe.
/// Before installation a linked vault may still be empty. Use its resolved
/// name in that case, or the wiki marker when the vault does not yet exist.
fn vault_folds_case(root: &Path, vault: &Path) -> bool {
    let resolved = path::realpath(vault, root).unwrap_or_else(|_| vault.to_owned());
    for entry in [vault.join("plugins"), resolved, root.join(WIKI_DIR)] {
        let Some(name) = entry.file_name() else {
            continue;
        };
        let Ok(original) = fs::symlink_metadata(&entry) else {
            continue;
        };
        let mut alias = name.to_ascii_uppercase();
        if alias == name {
            alias.make_ascii_lowercase();
        }
        if alias != name {
            return fs::symlink_metadata(entry.with_file_name(alias))
                .is_ok_and(|other| (other.dev(), other.ino()) == (original.dev(), original.ino()));
        }
    }
    false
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
    let mut fetched = pinned
        .assets
        .map(|(name, _)| (target.join(name), Vec::new()));
    for ((name, digest_pinned), (_, asset)) in pinned.assets.into_iter().zip(&mut fetched) {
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
        *asset = bytes;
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
    fetched: &[(PathBuf, Vec<u8>); 2],
    context: Context<'_>,
) -> Result<Option<String>, ConfigError> {
    let [(path, code), (manifest, data)] = fetched;
    let staged = filesystem::write_staged(path, code)
        .and_then(|code| filesystem::write_staged(manifest, data).map(|manifest| (code, manifest)));
    match staged {
        Ok((code, manifest)) => publish_assets(path, code, manifest, context)?,
        Err(error) => {
            return Ok(Some(format!(
                "Could not download {id} ({error}). Re-run `wiki config` to finish setup."
            )));
        }
    }
    Ok(None)
}

/// Replace the code first and restore it if publishing the manifest fails
/// or is interrupted. Each rename is atomic. A reader between renames or
/// a process crash can still see a mixed pair.
fn publish_assets(
    path: &Path,
    code: filesystem::Staged,
    manifest: filesystem::Staged,
    context: Context<'_>,
) -> Result<(), ConfigError> {
    let previous = match fs::symlink_metadata(path) {
        Ok(entry) => {
            let parent = path.parent().expect("a plugin lives in a folder");
            let folder = tempfile::Builder::new()
                .prefix(".wiki-")
                .tempdir_in(parent)
                .map_err(naming(parent))?;
            let backup = folder.path().join("main.js");
            // Preserve the link itself. A volume without hard links can
            // still back up a regular file by copying it.
            if entry.is_symlink() {
                let target = fs::read_link(path).map_err(naming(path))?;
                unix::fs::symlink(target, &backup).map_err(naming(&backup))?;
            } else if let Err(error) = fs::hard_link(path, &backup) {
                if !entry.is_file() {
                    return Err(naming(path)(error));
                }
                fs::copy(path, &backup).map_err(naming(path))?;
            }
            Some((folder, backup))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(naming(path)(error)),
    };
    let identity = code.identity()?;
    code.replace(context)?;
    if let Err(error) = manifest.replace(context) {
        restore_code(path, identity, previous)?;
        return Err(error.into());
    }
    Ok(())
}

/// Undo only this run's replacement. Another installer may already have
/// published its own code and manifest at the same names.
fn restore_code(
    path: &Path,
    identity: (u64, u64),
    previous: Option<(tempfile::TempDir, PathBuf)>,
) -> Result<(), ConfigError> {
    if !fs::symlink_metadata(path).is_ok_and(|entry| (entry.dev(), entry.ino()) == identity) {
        let mut reason = String::from("Cannot roll back plugin code that changed during setup");
        if let Some((folder, backup)) = previous {
            let _ = folder.keep();
            reason.push_str(&format!(
                " (previous code saved at {})",
                path::py_repr(&backup)
            ));
        }
        return Err(naming(path)(io::Error::other(reason)));
    }
    if let Some((folder, backup)) = previous {
        if let Err(error) = fs::rename(&backup, path) {
            // Leave the only copy where the diagnostic names it.
            let _ = folder.keep();
            return Err(naming(&backup)(error));
        }
    } else {
        fs::remove_file(path).map_err(naming(path))?;
    }
    Ok(())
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
/// that stands keeps its own. Skip dot-named entries ([`sorted_names`]) and
/// the release assets `reserved` in a managed plugin's top folder. A file
/// that is not regular is refused before it is read ([`read_regular`]).
///
/// # Errors
///
/// Returns the failure of the first step that fails, and
/// [`ConfigError::Interrupted`] where `context` asks the run to stop.
fn copy_tree(
    root: &Path,
    source: &Path,
    target: &Path,
    reserved: Option<[&str; 2]>,
    context: Context<'_>,
) -> Result<(), ConfigError> {
    filesystem::make_folders(target)?;
    for name in sorted_names(source)? {
        if reserved.is_some_and(|assets| {
            assets
                .iter()
                .any(|asset| name.as_bytes().eq_ignore_ascii_case(asset.as_bytes()))
        }) {
            continue;
        }
        let from = source.join(&name);
        let to = target.join(&name);
        if fs::metadata(&from).is_ok_and(|metadata| metadata.is_dir()) {
            copy_tree(root, &from, &to, None, context)?;
        } else {
            filesystem::write_atomic(&to, &read_regular(root, &from)?, context)?;
        }
    }
    Ok(())
}

/// An earlier copy must not change the contents of a later source. Compare
/// the folders by device and inode to catch links and case aliases alike.
#[derive(Default)]
struct PluginFolders {
    sources: Vec<(PathBuf, (u64, u64))>,
    targets: HashMap<(u64, u64), PathBuf>,
}

impl PluginFolders {
    fn record_source(&mut self, root: &Path, source: &Path) -> Result<(), ConfigError> {
        let from = fs::metadata(source).map_err(naming(source))?;
        self.sources
            .push((below(root, source), (from.dev(), from.ino())));
        Ok(())
    }

    fn record_target(&mut self, root: &Path, target: &Path) -> Result<(), ConfigError> {
        match fs::metadata(target) {
            Ok(to) => {
                // A staged plugin and its bundled assets share a single path.
                // Distinct aliases could each validate against an empty folder
                // and then overwrite or obstruct the other copy.
                let second = below(root, target);
                let first = self
                    .targets
                    .entry((to.dev(), to.ino()))
                    .or_insert_with(|| second.clone());
                if *first != second {
                    return Err(ConfigError::SharedTarget {
                        first: first.clone(),
                        second,
                    });
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(naming(target)(error)),
        }
        Ok(())
    }

    fn refuse_overlap(self) -> Result<(), ConfigError> {
        for (path, identity) in self.sources {
            if self.targets.contains_key(&identity) {
                return Err(ConfigError::Overlap { path });
            }
        }
        Ok(())
    }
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
    folders: &mut PluginFolders,
) -> Result<(), ConfigError> {
    refuse_link(root, source, links)?;
    refuse_not_folder(root, target, links)?;
    folders.record_source(root, source)?;
    folders.record_target(root, target)?;
    for name in sorted_names(source)? {
        let from = source.join(&name);
        let to = target.join(&name);
        if fs::metadata(&from).is_ok_and(|metadata| metadata.is_dir()) {
            refuse_copy_kinds(root, &from, &to, links, folders)?;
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
        refuse_asset_folder(root, target, staged, asset)?;
    }
    Ok(())
}

/// An asset replaces a file. A folder in the staged plugin would be
/// copied into the vault before the asset is written there.
fn refuse_asset_folder(
    root: &Path,
    target: &Path,
    staged: Option<&Path>,
    asset: &str,
) -> Result<(), ConfigError> {
    refuse_folder(root, &target.join(asset))?;
    if let Some(staged) = staged {
        let from = staged.join(asset);
        if fs::metadata(&from).is_ok_and(|metadata| metadata.is_dir()) {
            return Err(ConfigError::IsFolder {
                path: below(root, &from),
            });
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
    folders: &mut PluginFolders,
) -> Result<(), ConfigError> {
    refuse_not_folder(root, target, links)?;
    folders.record_target(root, target)?;
    for (name, entry) in visible(dir.entries()) {
        let to = target.join(name);
        match entry {
            DirEntry::Dir(child) => refuse_template_kinds(root, child, &to, links, folders)?,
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

/// Refuses a link git tracks or cannot check on the way to `path`.
fn refuse_link(root: &Path, path: &Path, links: &TrackedLinks<'_>) -> Result<(), ConfigError> {
    links.check_path(root, &below(root, path), |path, tracking| {
        let path = path.strip_prefix(root).unwrap_or(path).to_path_buf();
        match tracking {
            Tracking::Untracked => Ok(()),
            Tracking::Tracked => Err(ConfigError::TrackedLink { path }),
            Tracking::Unknown(failure) => Err(ConfigError::UncheckedLink { path, failure }),
        }
    })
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

/// Reads a vault setting from the planned writes or, if absent, from disk.
///
/// # Errors
///
/// Returns [`ConfigError::NotFile`] for a file that is not
/// regular, [`ConfigError::Io`] where it cannot be read, and
/// [`ConfigError::MalformedJson`], which names it, where it is not UTF-8
/// or does not read as JSON.
fn read_vault_json(
    root: &Path,
    path: &Path,
    texts: &[(PathBuf, Vec<u8>)],
) -> Result<Value, ConfigError> {
    let name = Path::new(VAULT).join(path.file_name().unwrap_or_default());
    let bytes = match texts.iter().find(|(planned, _)| planned == path) {
        Some((_, bytes)) => bytes.clone(),
        None => read_regular(root, path)?,
    };
    let text = codec::read_text(&bytes).map_err(|error| ConfigError::MalformedJson {
        name: name.clone(),
        reason: invalid_utf8(error.start()),
    })?;
    json::strict_loads(&text).map_err(|error| ConfigError::MalformedJson {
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
    use test_case::test_case;

    use super::*;

    /// Checks that bundled plugins skip hidden files during both preflight and copy,
    /// and a folder in place of a nested asset stops the install.
    #[test]
    fn a_template_checks_only_the_files_it_copies() -> anyhow::Result<()> {
        static PLUGIN: Dir<'_> = Dir::new(
            "plugins/notes",
            &[
                DirEntry::File(File::new("plugins/notes/.DS_Store", b"\0")),
                DirEntry::Dir(Dir::new(
                    "plugins/notes/sub",
                    &[
                        DirEntry::File(File::new("plugins/notes/sub/._data.json", b"\xff")),
                        DirEntry::File(File::new("plugins/notes/sub/data.json", b"{}")),
                    ],
                )),
            ],
        );
        let top = TempDir::new()?;
        let root = top.path();
        let target = root.join("notes");
        let data = target.join("sub/data.json");
        fs::create_dir_all(target.join(".DS_Store"))?;
        fs::create_dir_all(&data)?;
        let git = Git::new([]);
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);
        let links = TrackedLinks::new(&git, context);
        let check = || {
            refuse_template_kinds(
                root,
                &PLUGIN,
                &target,
                &links,
                &mut PluginFolders::default(),
            )
        };
        assert!(matches!(
            check(),
            Err(ConfigError::IsFolder { path }) if path == Path::new("notes/sub/data.json")
        ));
        fs::remove_dir(&data)?;
        check()?;
        write_template(&PLUGIN, &target, context)?;
        assert!(target.join(".DS_Store").is_dir());
        assert!(!target.join("sub/._data.json").exists());
        assert_eq!(fs::read(data)?, b"{}");
        Ok(())
    }

    /// Checks that a corrupt second asset leaves the installed pair intact,
    /// then a verified retry replaces both files.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test supplies a local curl and installed files"
    )]
    fn both_assets_must_match_before_either_is_replaced() -> anyhow::Result<()> {
        // The digests of "code" and "{}".
        let pinned = Pinned {
            id: "notes",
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
        let folder = TempDir::new()?;
        let curl = folder.path().join("curl");
        fs::write(
            &curl,
            r#"#!/bin/sh
case "$*" in
  *https://example.invalid/main.js) printf code ;;
  *https://example.invalid/manifest.json) printf %s "$MANIFEST" ;;
  *) exit 1 ;;
esac
"#,
        )?;
        fs::set_permissions(&curl, Permissions::from_mode(0o755))?;
        let plugin = folder.path().join("notes");
        fs::create_dir(&plugin)?;
        let code = plugin.join("main.js");
        let manifest = plugin.join("manifest.json");
        fs::write(&code, "old")?;
        fs::write(&manifest, r#"{"v": 1}"#)?;
        let stopped = AtomicBool::new(false);
        let install = |body: &str| {
            let env = [
                (OsString::from("PATH"), folder.path().as_os_str().to_owned()),
                (OsString::from("MANIFEST"), OsString::from(body)),
            ];
            download(&pinned, &plugin, &env, Context::new(&stopped))
        };
        let warning = install("wrong")?.expect("a failed digest check");
        assert!(
            warning.contains("Refused notes: manifest.json digest"),
            "{warning}"
        );
        assert_eq!(fs::read(&code)?, b"old");
        assert_eq!(fs::read(&manifest)?, br#"{"v": 1}"#);
        assert_eq!(fs::read_dir(&plugin)?.count(), 2);

        fs::remove_file(&manifest)?;
        assert_eq!(install("{}")?, None);
        assert_eq!(fs::read(&code)?, b"code");
        assert_eq!(fs::read(&manifest)?, b"{}");
        let mode = |path: &Path| fs::metadata(path).map(|file| file.permissions().mode() & 0o777);
        assert_eq!(mode(&manifest)?, mode(&code)?);
        assert_eq!(fs::read_dir(&plugin)?.count(), 2);
        Ok(())
    }

    /// Checks that a failed second write discards the first temporary file
    /// and warns without replacing the running plugin.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test supplies the installed code"
    )]
    fn a_staging_failure_keeps_the_installed_plugin() -> anyhow::Result<()> {
        let folder = TempDir::new()?;
        let code = folder.path().join("main.js");
        fs::write(&code, "old")?;
        let fetched = [
            (code.clone(), b"new".to_vec()),
            (folder.path().join("missing/manifest.json"), b"{}".to_vec()),
        ];
        let stopped = AtomicBool::new(false);
        let warning = install_assets("notes", &fetched, Context::new(&stopped))?
            .expect("missing destination folder");
        assert!(
            warning.starts_with("Could not download notes ("),
            "{warning}"
        );
        assert_eq!(fs::read(code)?, b"old");
        assert_eq!(fs::read_dir(folder.path())?.count(), 1);
        Ok(())
    }

    /// A directory that takes the manifest's place after preflight stops
    /// the second rename. The first asset must return to its prior state.
    #[test]
    fn a_failed_manifest_rename_restores_the_code() -> anyhow::Result<()> {
        let folder = TempDir::new()?;
        let code = folder.path().join("main.js");
        let manifest = folder.path().join("manifest.json");
        fs::create_dir(&manifest)?;
        let fetched = [
            (code.clone(), b"new".to_vec()),
            (manifest.clone(), b"{}".to_vec()),
        ];
        let stopped = AtomicBool::new(false);
        let install = || install_assets("notes", &fetched, Context::new(&stopped));
        assert!(matches!(install(), Err(ConfigError::Write(_))));
        assert!(!code.exists());
        filesystem::write_atomic(&code, b"old", Context::new(&stopped))?;
        assert!(matches!(install(), Err(ConfigError::Write(_))));
        assert_eq!(fs::read(&code)?, b"old");
        fs::remove_file(&code)?;
        unix::fs::symlink("local-copy", &code)?;
        assert!(matches!(install(), Err(ConfigError::Write(_))));
        assert_eq!(fs::read_link(&code)?, Path::new("local-copy"));
        assert!(manifest.is_dir());
        assert_eq!(fs::read_dir(folder.path())?.count(), 2);
        Ok(())
    }

    /// Checks that a read-only plugin folder leaves the previous release
    /// available at the backup path named by the rollback error.
    #[test]
    fn a_failed_rollback_keeps_the_reported_backup() -> anyhow::Result<()> {
        if rustix::process::geteuid().is_root() {
            return Ok(());
        }
        let folder = TempDir::new()?;
        let saved = TempDir::new_in(folder.path())?;
        let backup = saved.path().join("main.js");
        let code = folder.path().join("main.js");
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);
        filesystem::write_atomic(&backup, b"old", context)?;
        let staged = filesystem::write_staged(&code, b"new")?;
        let identity = staged.identity()?;
        staged.replace(context)?;

        let permissions = fs::metadata(folder.path())?.permissions();
        fs::set_permissions(folder.path(), Permissions::from_mode(0o555))?;
        let result = restore_code(&code, identity, Some((saved, backup.clone())));
        fs::set_permissions(folder.path(), permissions)?;
        let error = result.expect_err("the folder is read-only");
        assert!(error.to_string().contains(&path::py_repr(&backup)));
        assert_eq!(fs::read(backup)?, b"old");
        assert_eq!(fs::read(code)?, b"new");
        Ok(())
    }

    /// A second install between our code rename and rollback keeps both
    /// of its files. A previous release stays at the reported backup path.
    #[test_case(false ; "first install")]
    #[test_case(true ; "refresh")]
    fn rollback_leaves_a_later_install_intact(refresh: bool) -> anyhow::Result<()> {
        let folder = TempDir::new()?;
        let code = folder.path().join("main.js");
        let manifest = folder.path().join("manifest.json");
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);
        let previous = if refresh {
            let saved = TempDir::new_in(folder.path())?;
            let backup = saved.path().join("main.js");
            filesystem::write_atomic(&backup, b"old", context)?;
            Some((saved, backup))
        } else {
            None
        };
        let backup = previous.as_ref().map(|(_, path)| path.clone());
        let staged = filesystem::write_staged(&code, b"interrupted")?;
        let identity = staged.identity()?;
        staged.replace(context)?;
        let release = [
            (code.clone(), b"later".to_vec()),
            (manifest.clone(), b"{}".to_vec()),
        ];
        assert_eq!(install_assets("notes", &release, context)?, None);
        let error = restore_code(&code, identity, previous).expect_err("the code changed");
        assert!(error.to_string().contains("changed during setup"));
        assert_eq!(fs::read(&code)?, b"later");
        assert_eq!(fs::read(manifest)?, b"{}");
        if let Some(backup) = backup {
            assert!(error.to_string().contains(&path::py_repr(&backup)));
            assert_eq!(fs::read(backup)?, b"old");
        }
        Ok(())
    }

    /// Checks that a local curl config cannot redirect downloaded bytes to a file.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test supplies a local release and curl config"
    )]
    fn a_download_ignores_the_users_curl_config() -> anyhow::Result<()> {
        let home = TempDir::new()?;
        let asset = home.path().join("main.js");
        let output = home.path().join("unexpected");
        fs::write(&asset, "release\n")?;
        fs::write(
            home.path().join(".curlrc"),
            format!("output = \"{}\"\n", output.display()),
        )?;
        let env = [
            (OsString::from("PATH"), OsString::from("/usr/bin:/bin")),
            (OsString::from("HOME"), home.path().as_os_str().to_owned()),
        ];
        let url = format!("file://{}", asset.display());
        let stopped = AtomicBool::new(false);
        let fetched = fetch(&url, &env, Context::new(&stopped))?;
        assert_eq!(fetched.as_deref(), Ok(&b"release\n"[..]));
        assert!(!output.exists());
        Ok(())
    }
}
