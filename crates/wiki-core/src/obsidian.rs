//! The Obsidian integration, v1's `Wiki.update_config` and
//! `wiki/core/_obsidian.py`: the staged `.wiki/obsidian/` config, seeded from
//! the bundled template, installed into the vault's `.obsidian/`, with the
//! pinned plugin code downloaded and the bundled plugin copied and enabled.
//!
//! Every file a run writes is v1's, byte for byte and mode for mode. A plugin
//! download runs `curl`, so a machine without it finishes setup as one
//! offline does, with a warning that says to run the command again.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::fs::FileTimes;
use std::fs::Permissions;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use include_dir::Dir;
use include_dir::DirEntry;
use sha2::Digest as _;
use sha2::Sha256;
use wiki_pytext::codec;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Value;
use wiki_pytext::path;
use wiki_pytext::repr;
use wiki_pytext::text;

use crate::asset;
use crate::child;
use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::filesystem;
use crate::filesystem::MakeFoldersError;
use crate::filesystem::WriteAtomicError;
use crate::git::Git;
use crate::notice::Notice;
use crate::run::Run;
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

/// The mode of a file of the bundled template, as a package installs it.
const TEMPLATE_FILE_MODE: u32 = 0o644;

/// The mode of a folder of the bundled template, as a package installs it.
const TEMPLATE_FOLDER_MODE: u32 = 0o755;

/// The seconds a download waits to connect, and for a byte once connected,
/// v1's socket timeout.
const TIMEOUT_SECONDS: &str = "10";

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
    /// A file or folder cannot be read, copied or given its mode.
    #[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
    Io {
        /// The file or folder the failed call names.
        path: PathBuf,
        /// The error of the call.
        error: io::Error,
    },
    /// A file cannot be written.
    #[error(transparent)]
    Write(WriteAtomicError),
    /// A file of the staged config does not read as JSON.
    #[error("{0}")]
    StagedJson(json::LoadError),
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
            shown: repr::py_repr_code_points(codec::decode_surrogateescape(bytes)),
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
/// The files take the modes a package installs them with, as v1 copies
/// them from its package with their modes.
///
/// # Errors
///
/// Returns [`ConfigError::Folder`] where `.wiki/` cannot be made, and
/// [`ConfigError::Io`] where a file or folder of the template cannot be
/// written or given its mode.
pub fn seed_template(root: &Path) -> Result<(), ConfigError> {
    let staged = root.join(STAGED);
    if fs::metadata(&staged).is_ok() {
        return Ok(());
    }
    let parent = staged
        .parent()
        .expect("the staged config should lie in a folder");
    filesystem::make_folders(parent)?;
    write_template(&asset::OBSIDIAN, &staged)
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
/// of `app.json` the vault holds no value for is seeded. Other plugins, and
/// a value the vault already holds, are left as they are.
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
    let result = updated(git, root, offline, env, &DOWNLOADED, context, &mut notices);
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

/// Installs the staged config as [`update_config`] does, with `downloaded`
/// the plugins whose code is downloaded, and pushes each notice onto
/// `notices` as it is emitted.
fn updated(
    git: &Git,
    root: &Path,
    offline: Option<&OsStr>,
    env: &[(OsString, OsString)],
    downloaded: &[Pinned],
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<String>, ConfigError> {
    let offline = is_offline(offline)?;
    let mut warnings = Vec::new();
    // Restore the root's marker before anything else: the notice says so,
    // and the warnings mean a setup left unfinished.
    notices.extend(sweep::ensure_settings(git, root, Asked::NotYet, context)?);
    seed_template(root)?;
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
            copy_tree(&source, &target)?;
            let pinned = downloaded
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
    // Write or merge each top-level JSON file of the staged config.
    for name in sorted_names(&staged)? {
        if !name.as_bytes().ends_with(b".json") {
            continue;
        }
        let source = staged.join(&name);
        let shown = name.to_string_lossy();
        let bytes = fs::read(&source).map_err(naming(&source))?;
        let text = codec::read_text(&bytes).map_err(|error| ConfigError::MalformedJson {
            name: format!("{STAGED}/{shown}"),
            reason: invalid_utf8(error.start()),
        })?;
        let target = vault.join(&name);
        if fs::metadata(&target).is_err() {
            filesystem::write_atomic(&target, text.as_bytes(), context)?;
            continue;
        }
        let source = json::loads(&text).map_err(ConfigError::StagedJson)?;
        let existing = read_vault_json(&target)?;
        let merged = merge_settings(&existing, &source, &shown)?;
        write_json(&target, &merged, context)?;
    }
    // Enable the bundled plugins, which the staged list does not name.
    let target = vault.join("community-plugins.json");
    let existing = if fs::metadata(&target).is_ok() {
        read_vault_json(&target)?
    } else {
        Value::List(Vec::new())
    };
    let bundled = Value::List(BUNDLED.map(|id| Value::Str(id.to_owned())).to_vec());
    let merged = merge_settings(&existing, &bundled, "community-plugins.json")?;
    write_json(&target, &merged, context)?;
    // Seed each key of app.json the vault holds no value for: a value the
    // user chose stands.
    let target = vault.join("app.json");
    let existing = if fs::metadata(&target).is_ok() {
        read_vault_json(&target)?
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
        write_json(&target, &merged, context)?;
    }
    Ok(warnings)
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

/// Writes the embedded folder `dir` at `path`, as Python's `copytree` copies
/// a package folder: the folder is made, each file written under its
/// package mode, each folder below made the same way, and the folder given
/// its package mode last.
#[expect(
    clippy::disallowed_methods,
    reason = "v1 copies the template with `shutil`, which writes each file in place"
)]
fn write_template(dir: &Dir<'_>, path: &Path) -> Result<(), ConfigError> {
    fs::create_dir(path).map_err(naming(path))?;
    for entry in dir.entries() {
        let name = entry
            .path()
            .file_name()
            .expect("an entry of an embedded folder should have a name");
        let target = path.join(name);
        match entry {
            DirEntry::Dir(child) => write_template(child, &target)?,
            DirEntry::File(file) => {
                fs::write(&target, file.contents()).map_err(naming(&target))?;
                set_mode(&target, TEMPLATE_FILE_MODE)?;
            }
        }
    }
    set_mode(path, TEMPLATE_FOLDER_MODE)
}

/// Copies the folder `source` into `target`, as Python's `copytree` with
/// `dirs_exist_ok` set copies it: `target` and each folder below it are made
/// where missing, each file is copied over what stands at its name, a link
/// is followed, and each file and folder takes the mode and times of its
/// source, a folder once its contents are copied.
///
/// # Errors
///
/// Returns the failure of the first call that fails, where v1 copies on and
/// raises the list of every failure at the end.
#[expect(
    clippy::disallowed_methods,
    reason = "v1 copies the staged plugins with `shutil`, which writes each file in place"
)]
fn copy_tree(source: &Path, target: &Path) -> Result<(), ConfigError> {
    filesystem::make_folders(target)?;
    for name in sorted_names(source)? {
        let from = source.join(&name);
        let to = target.join(&name);
        let metadata = fs::metadata(&from).map_err(naming(&from))?;
        if metadata.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            fs::write(&to, fs::read(&from).map_err(naming(&from))?).map_err(naming(&to))?;
            copy_stat(&from, &to)?;
        }
    }
    copy_stat(source, target)
}

/// Gives `target` the mode and the access and modification times of
/// `source`, as Python's `copystat` does.
fn copy_stat(source: &Path, target: &Path) -> Result<(), ConfigError> {
    let metadata = fs::metadata(source).map_err(naming(source))?;
    let times = FileTimes::new()
        .set_accessed(metadata.accessed().map_err(naming(source))?)
        .set_modified(metadata.modified().map_err(naming(source))?);
    fs::File::open(target)
        .and_then(|file| file.set_times(times))
        .map_err(naming(target))?;
    set_mode(target, metadata.permissions().mode() & 0o7777)
}

/// Gives the file or folder `path` the mode `mode`.
fn set_mode(path: &Path, mode: u32) -> Result<(), ConfigError> {
    fs::set_permissions(path, Permissions::from_mode(mode)).map_err(naming(path))
}

/// Returns the names in the folder `folder`, in the order of their code
/// points, as Python sorts a folder's paths.
fn sorted_names(folder: &Path) -> Result<Vec<OsString>, ConfigError> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder).map_err(naming(folder))? {
        names.push(entry.map_err(naming(folder))?.file_name());
    }
    names.sort_by(|first, second| {
        codec::decode_surrogateescape(first.as_bytes())
            .cmp(codec::decode_surrogateescape(second.as_bytes()))
    });
    Ok(names)
}

/// Reads the vault's JSON file `path`, as v1's `_read_vault_json` does.
///
/// # Errors
///
/// Returns [`ConfigError::Io`] where it cannot be read, and
/// [`ConfigError::MalformedJson`], which names it, where it is not UTF-8
/// or does not read as JSON.
fn read_vault_json(path: &Path) -> Result<Value, ConfigError> {
    let name = format!(
        "{VAULT}/{}",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    let bytes = fs::read(path).map_err(naming(path))?;
    let text = codec::read_text(&bytes).map_err(|error| ConfigError::MalformedJson {
        name: name.clone(),
        reason: invalid_utf8(error.start()),
    })?;
    json::loads(&text).map_err(|error| ConfigError::MalformedJson {
        name,
        reason: error.to_string(),
    })
}

/// Writes `value` to the file `path` as v1 writes a merged file: Python's
/// JSON text indented by two spaces, and a line break.
fn write_json(path: &Path, value: &Value, context: Context<'_>) -> Result<(), ConfigError> {
    let mut text = json::dumps(
        value,
        DumpOptions {
            indent: Some(2),
            ..DumpOptions::default()
        },
    );
    text.push('\n');
    filesystem::write_atomic(path, text.as_bytes(), context)?;
    Ok(())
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

/// Returns whether Python's `==` holds `first` and `second` equal: numbers
/// by their value, whatever their type, `True` and `False` among them, and
/// an object by its keys and their values, in any order.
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
    use std::sync::atomic::AtomicBool;

    use tempfile::TempDir;

    use super::*;

    /// Checks that an interrupt from the settings restore or from a write
    /// becomes the run's own, and that any other failure keeps its own
    /// variant.
    #[test]
    fn an_interrupt_from_any_step_is_the_runs_own() {
        let stopped = [
            ConfigError::from(SweepError::Interrupted(Interrupted)),
            ConfigError::from(WriteAtomicError::Interrupted(Interrupted)),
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
    }

    /// Checks that a download whose assets match their digests places both,
    /// fetching each from its own URL, and that a run asked to stop while
    /// curl runs stops with nothing placed.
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

    /// Checks that an install whose download brings the pinned code writes
    /// it beside the staged settings of the template's plugin, under the
    /// mode a new file takes, with no warning, and enables the plugin.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a stand-in curl and the wiki it installs into"
    )]
    fn an_install_writes_the_downloaded_code_and_enables_its_plugin() -> anyhow::Result<()> {
        let top = TempDir::new()?;
        let root = top.path().join("wiki");
        let bin = top.path().join("bin");
        fs::create_dir_all(root.join(".wiki"))?;
        fs::create_dir(&bin)?;
        fs::write(root.join(".wiki/settings.json"), "{}\n")?;
        fs::write(root.join("_index.md"), "x\n")?;
        let curl = bin.join("curl");
        fs::write(&curl, "#!/bin/sh\nprintf CODE\n")?;
        fs::set_permissions(&curl, Permissions::from_mode(0o755))?;
        // The template's plugin, with each asset pinned to the digest of
        // `CODE`.
        let id = DOWNLOADED[0].id;
        let digest = "07a9d7b4a9a23915a61bc89bb0357bf47b348cf4174eb965bb1df8fbfa18b0b5";
        let pinned = [Pinned {
            id,
            url: "https://example.invalid/{asset}",
            assets: [("main.js", digest), ("manifest.json", digest)],
        }];
        let git = Git::new([(OsString::from("PATH"), OsString::from("/nonexistent"))]);
        let env = [(OsString::from("PATH"), bin.into_os_string())];
        let interrupted = AtomicBool::new(false);
        let mut notices = Vec::new();
        let warnings = updated(
            &git,
            &root,
            None,
            &env,
            &pinned,
            Context::new(&interrupted),
            &mut notices,
        )?;
        assert_eq!(warnings, Vec::<String>::new());
        let plugin = root.join(VAULT).join("plugins").join(id);
        // A file's mode is the one a new file takes, which the umask decides.
        let new = fs::File::create(top.path().join("new"))?
            .metadata()?
            .permissions()
            .mode()
            & 0o777;
        for name in ["main.js", "manifest.json"] {
            assert_eq!(fs::read(plugin.join(name))?, b"CODE");
            assert_eq!(
                fs::metadata(plugin.join(name))?.permissions().mode() & 0o777,
                new
            );
        }
        assert!(plugin.join("data.json").is_file());
        let enabled = fs::read_to_string(root.join(VAULT).join("community-plugins.json"))?;
        assert!(
            matches!(json::loads(&enabled)?, Value::List(ids) if ids.contains(&Value::Str(id.to_owned()))),
            "{enabled}"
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
