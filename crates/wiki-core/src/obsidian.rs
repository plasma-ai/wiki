//! Installs the staged `.wiki/obsidian/` configuration into the vault's `.obsidian/`.
//!
//! `init` and `config` run [`check_vault`] before their first write. If the
//! stage is missing, preflight reads the embedded template [`seed_template`]
//! will copy. Installation repeats the JSON merges with current data.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::fs::OpenOptions;
use std::io;
use std::io::Read as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use include_dir::Dir;
use include_dir::DirEntry;
use wiki_pytext::codec;
use wiki_pytext::json::LoadError;
use wiki_pytext::path;
use wiki_pytext::repr;
use wiki_pytext::text;

use crate::asset;
use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::filesystem;
use crate::filesystem::MakeFoldersError;
use crate::filesystem::WriteAtomicError;
use crate::git::Git;
use crate::path_error::IoResultExt as _;
use crate::path_error::PathError;
use crate::run::Run;
use crate::sweep;
use crate::sweep::Asked;
use crate::sweep::SweepError;
use crate::tracked::TrackedLinks;
use crate::tracked::Tracking;

mod check;
mod plugins;
mod settings;

pub use crate::obsidian::check::check_vault;
pub use crate::obsidian::settings::merge_settings;

/// The environment variable that disables plugin downloads.
pub const OFFLINE_MODE: &str = "OFFLINE_MODE";

const STAGED: &str = ".wiki/obsidian";
const VAULT: &str = ".obsidian";
const PLUGINS: &str = "plugins";

/// An invalid value of [`OFFLINE_MODE`].
#[derive(Debug, thiserror::Error)]
#[error("{OFFLINE_MODE} must be \"true\" or \"false\", got {shown}.")]
pub struct OfflineModeError {
    /// The value, as Python's `repr` writes it.
    shown: String,
}

/// A failure to check, seed or install an Obsidian configuration.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The value of [`OFFLINE_MODE`] is invalid.
    #[error(transparent)]
    Offline(#[from] OfflineModeError),
    /// The settings file cannot be restored, including when Git still holds it.
    #[error(transparent)]
    Settings(SweepError),
    /// A folder cannot be made.
    #[error(transparent)]
    Folder(#[from] MakeFoldersError),
    /// A filesystem operation failed while reading, checking or restoring a path.
    #[error("{}: {}", codec::os_error_text(.error), path::py_repr(.path))]
    Io {
        /// The file or folder the failed call names.
        path: PathBuf,
        /// The error of the call.
        error: io::Error,
    },
    /// A staged or installed file opened for reading is not a regular file.
    #[error("Cannot read {} (not a regular file).", path::diagnostic(.path))]
    NotFile {
        /// The file, below the root.
        path: PathBuf,
    },
    /// Preflight found a non-regular file in a staged plugin.
    #[error(
        "Cannot install the Obsidian config: {} is not a regular file.",
        path::diagnostic(.path)
    )]
    NotRegular {
        /// The file, below the root.
        path: PathBuf,
    },
    /// Preflight could not open a staged plugin file for reading.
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
    /// A file or broken link occupies a required folder.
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
    /// A folder occupies a file destination.
    #[error("Cannot install the Obsidian config: {} is a folder.", path::diagnostic(.path))]
    IsFolder {
        /// The file, below the root.
        path: PathBuf,
    },
    /// A read or a write would follow a symlink tracked by Git.
    #[error(
        "Cannot install the Obsidian config: {} is a symlink git tracks.",
        path::diagnostic(.path)
    )]
    TrackedLink {
        /// The link, relative to the root if it lies below it.
        path: PathBuf,
    },
    /// Git could not determine whether it tracks a symlink setup would follow.
    #[error(
        "Cannot install the Obsidian config: {} is a symlink, and git could not tell whether it \
        is tracked ({failure}).",
        path::diagnostic(.path)
    )]
    UncheckedLink {
        /// The link, relative to the root if it lies below it.
        path: PathBuf,
        /// Git's diagnostic or the reason it could not run.
        failure: String,
    },
    /// Git could not be run, or a pipe failed (see [`Git::run`]).
    #[error(transparent)]
    Git(RunChildError),
    /// A file cannot be written.
    #[error(transparent)]
    Write(WriteAtomicError),
    /// A staged integer exceeds Python's digit limit. The message omits the path.
    #[error("{0}")]
    StagedJson(LoadError),
    /// A staged or installed file is not UTF-8 or does not parse as JSON.
    #[error("Malformed JSON in {}: {reason}", path::diagnostic(.name))]
    MalformedJson {
        /// The file, below the root.
        name: PathBuf,
        /// Why decoding or parsing failed.
        reason: String,
    },
    /// The top-level JSON values have incompatible types, named as in Python.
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

/// Returns whether [`OFFLINE_MODE`] disables plugin downloads.
///
/// Ignores case and surrounding whitespace. Only `true` disables downloads.
/// A missing or blank value means `false`.
///
/// # Errors
///
/// Returns [`OfflineModeError`] for any other value.
pub fn is_offline(value: Option<&OsStr>) -> Result<bool, OfflineModeError> {
    let bytes = value.unwrap_or_default().as_bytes();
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

/// Undecodable bytes in an environment value are Python surrogate escapes.
/// Each one stops whitespace stripping and breaks the context for lowering
/// a Greek capital sigma.
fn stripped_lower(bytes: &[u8]) -> Vec<u32> {
    let mut points = Vec::new();
    for (index, chunk) in bytes.utf8_chunks().enumerate() {
        let mut valid = chunk.valid();
        if index == 0 {
            valid = text::lstrip(valid);
        }
        if chunk.invalid().is_empty() {
            valid = text::rstrip(valid);
        }
        points.extend(text::lower(valid).chars().map(u32::from));
        points.extend(codec::decode_surrogateescape(chunk.invalid()));
    }
    points
}

/// Seeds a missing `.wiki/obsidian/` from the bundled template.
///
/// Leaves an existing stage alone. New files and folders get the permissions
/// of an ordinary create in their parent directory.
///
/// # Errors
///
/// Returns [`ConfigError::Folder`] if a folder cannot be created,
/// [`ConfigError::Write`] if a file cannot be written, or
/// [`ConfigError::Interrupted`] if the run is asked to stop.
pub fn seed_template(root: &Path, context: Context<'_>) -> Result<(), ConfigError> {
    let staged = root.join(STAGED);
    if fs::metadata(&staged).is_ok() {
        return Ok(());
    }
    write_template(&asset::OBSIDIAN, &staged, context)
}

/// Installs the staged configuration and returns any plugin download warnings.
///
/// Call [`check_vault`] before writing. Setup restores a missing wiki settings
/// file, seeds the template, then copies the staged plugins and installs their
/// managed releases. It reads and merges all top-level JSON files before
/// writing any of them (see [`merge_settings`]). It enables the bundled plugins
/// and supplies missing `app.json` defaults without overriding user choices.
///
/// `offline` is the value of [`OFFLINE_MODE`]. `curl` runs in `env`.
/// A skipped or failed download leaves the installed release in place.
///
/// # Errors
///
/// Returns the first [`ConfigError`] from checking the offline setting,
/// restoring settings, copying plugins, merging JSON or writing files.
/// Earlier writes remain in place and [`Run`] retains their notices.
pub fn update_config(
    git: &Git,
    root: &Path,
    offline: Option<&OsStr>,
    env: &[(OsString, OsString)],
    context: Context<'_>,
) -> Run<Vec<String>, ConfigError> {
    Run::collect(|notices| {
        let offline = is_offline(offline)?;
        notices.extend(sweep::ensure_settings(git, root, Asked::NotYet, context)?);
        seed_template(root, context)?;

        let staged = root.join(STAGED);
        let vault = root.join(VAULT);
        filesystem::make_folder(&vault)?;
        let plugins = vault.join(PLUGINS);
        let warnings =
            plugins::install_staged(root, &staged.join(PLUGINS), &plugins, offline, env, context)?;
        plugins::install_bundled(&plugins, context)?;

        let source = StagedConfig::Folder(&staged);
        for (path, text) in settings::plan(root, &source, None)? {
            filesystem::write_atomic(&path, text.as_bytes(), context)?;
        }
        Ok(warnings)
    })
}

/// Preflight uses the embedded template until setup creates the stage.
enum StagedConfig<'a> {
    Folder(&'a Path),
    Template,
}

fn write_template(dir: &Dir<'_>, path: &Path, context: Context<'_>) -> Result<(), ConfigError> {
    filesystem::make_folders(path)?;
    for (name, entry) in visible(dir) {
        let target = path.join(name);
        match entry {
            DirEntry::Dir(child) => write_template(child, &target, context)?,
            DirEntry::File(file) => filesystem::write_atomic(&target, file.contents(), context)?,
        }
    }
    Ok(())
}

/// Setup ignores dot files and folders, including macOS AppleDouble files.
fn visible<'a>(dir: &Dir<'a>) -> impl Iterator<Item = (&'a OsStr, &'a DirEntry<'a>)> {
    dir.entries().iter().filter_map(|entry| {
        let name = entry
            .path()
            .file_name()
            .expect("an entry of an embedded folder should have a name");
        (!name.as_bytes().starts_with(b".")).then_some((name, entry))
    })
}

/// Sorts visible names by Python code point, including surrogate escapes.
fn sorted_names(folder: &Path) -> Result<Vec<OsString>, ConfigError> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder).with_path(folder)? {
        let name = entry.with_path(folder)?.file_name();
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

/// A plugin copy can supply a dangling link's target. Refuse the link before
/// deciding that a plugin folder or a vault setting is missing.
fn input_metadata(
    root: &Path,
    path: &Path,
    links: Option<&TrackedLinks<'_>>,
) -> Result<Option<fs::Metadata>, ConfigError> {
    if let Some(links) = links {
        check_link(root, path, links)?;
    }
    match fs::metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => Ok(None),
        result => Ok(Some(result.with_path(path)?)),
    }
}

/// Refuses tracked links and links Git cannot classify on the way to `path`.
fn check_link(root: &Path, path: &Path, links: &TrackedLinks<'_>) -> Result<(), ConfigError> {
    links.check_path(root, &below(root, path), |path, tracking| {
        let path = path.strip_prefix(root).unwrap_or(path).to_path_buf();
        match tracking {
            Tracking::Untracked => Ok(()),
            Tracking::Tracked => Err(ConfigError::TrackedLink { path }),
            Tracking::Unknown(failure) => Err(ConfigError::UncheckedLink { path, failure }),
        }
    })
}

/// Opens without waiting for a FIFO writer. Regular reads ignore `O_NONBLOCK`.
fn open_nonblocking(path: &Path) -> io::Result<fs::File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

fn read_regular(root: &Path, path: &Path) -> Result<Vec<u8>, ConfigError> {
    let not_file = || ConfigError::NotFile {
        path: below(root, path),
    };
    let mut file = match open_nonblocking(path) {
        // Opening a Unix socket fails with ENXIO on Linux and EOPNOTSUPP on macOS.
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENXIO | libc::EOPNOTSUPP)) => {
            return Err(not_file());
        }
        opened => opened.with_path(path)?,
    };
    // Check the handle so swapping the path cannot change what we read.
    if !file.metadata().with_path(path)?.is_file() {
        return Err(not_file());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).with_path(path)?;
    Ok(bytes)
}

fn below(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root)
        .expect("a path the install makes should lie below the root")
        .to_path_buf()
}
