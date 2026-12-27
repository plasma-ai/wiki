//! Shared checks and stamps for commands that plan changes across a wiki.
//!
//! A sweep must not adopt pages using defaults if settings are misplaced
//! or Git holds a missing settings file. Read-only commands such as
//! `map` and `search` can still inspect the wiki.

use std::array;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::str;

use wiki_pytext::path;
use wiki_pytext::time::OutOfRangeError;

use crate::child::RunChildError;
use crate::clock;
use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::filesystem;
use crate::filesystem::LinkIdentity;
use crate::filesystem::MakeFoldersError;
use crate::filesystem::WriteAtomicError;
use crate::git;
use crate::git::Git;
use crate::git::Input;
use crate::git::IrregularInput;
use crate::notice::Notice;
use crate::settings::CheckSettingsError;
use crate::settings::SETTINGS;
use crate::settings::TimestampPolicy;
use crate::walk::INDEX;
use crate::walk::Tree;

const LEGACY_SETTINGS: &str = "_config/settings.json";

/// An empty object selects the defaults for every setting.
const RESTORED_SETTINGS: &[u8] = b"{}\n";

/// Matches paths against all ignore rules, including the user's own.
const PATTERNS_PROBE: [&str; 5] = [
    "--no-optional-locks",
    "check-ignore",
    "-z",
    "--stdin",
    "--no-index",
];

/// Removes tracked paths from the matches and identifies each rule.
const INDEX_PROBE: [&str; 5] = ["--no-optional-locks", "check-ignore", "-z", "-v", "--stdin"];

/// The result of this run's Git lookup for a missing settings file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// No lookup has been needed.
    NotYet,
    /// Git did not report a copy in HEAD or the index.
    NotHeld,
}

/// A failed check or stamp during a sweep.
#[derive(Debug, thiserror::Error)]
pub enum SweepError {
    /// A sweep would ignore these settings and index their folder.
    #[error(
        "Found {LEGACY_SETTINGS}. Back up `_config/` and any existing `.wiki/` folder. \
         Move `_config/` to `.wiki/`, merging their contents if both exist. \
         Then run `wiki config` and `wiki update`."
    )]
    MisplacedSettings,
    /// Default settings could expose pages excluded by the missing file.
    #[error(
        "{SETTINGS} is missing, but git still holds it. Restore it from git and rerun: \
        the file is recreated with default settings only when git does not hold it."
    )]
    LostSettings,
    /// The run's instant cannot be expressed in the wiki's time zone.
    #[error("Cannot stamp pages in the wiki's time zone: {0}.")]
    Clock(#[source] OutOfRangeError),
    /// Git could not start or a pipe failed.
    #[error(transparent)]
    Git(RunChildError),
    /// An ignore file is a FIFO, so Git would wait for a writer.
    #[error(transparent)]
    Input(IrregularInput),
    /// A Git ignore record has an invalid decimal line number.
    #[error("git check-ignore returned an invalid line number: {0}")]
    PatternLine(String),
    /// The settings file is inaccessible.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The settings folder could not be created.
    #[error(transparent)]
    SettingsFolder(MakeFoldersError),
    /// The missing settings file could not be restored.
    #[error(transparent)]
    SettingsWrite(WriteAtomicError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(SweepError, RunChildError, Git);

/// Formats the run's instant in the wiki's time zone.
///
/// # Errors
///
/// Returns [`SweepError::Clock`] if the local date falls outside years 1 to 9999.
pub fn stamp(policy: &TimestampPolicy, pinned: Option<i64>) -> Result<String, SweepError> {
    let now = clock::now(pinned, &policy.zone).map_err(SweepError::Clock)?;
    Ok(now.strftime(&policy.format))
}

/// Refuses to index a folder that holds wiki settings.
///
/// # Errors
///
/// Returns [`SweepError::MisplacedSettings`] if `_config/settings.json` is a file
/// or a symlink to one.
pub(crate) fn check_layout(root: &Path) -> Result<(), SweepError> {
    if fs::metadata(root.join(LEGACY_SETTINGS)).is_ok_and(|metadata| metadata.is_file()) {
        return Err(SweepError::MisplacedSettings);
    }
    Ok(())
}

/// Checks whether Git holds a missing settings file.
///
/// Only a missing path triggers a lookup. The settings reader reports other
/// access errors. Pass the result to subsequent checks and restores to reuse
/// the answer for this run.
///
/// # Errors
///
/// Returns [`SweepError::LostSettings`] if Git holds the file, or the
/// failures of [`settings_in_git`] as [`SweepError::Git`] or
/// [`SweepError::Interrupted`].
pub fn refuse_lost_settings(
    git: &Git,
    root: &Path,
    asked: Asked,
    context: Context<'_>,
) -> Result<Asked, SweepError> {
    let missing = fs::metadata(root.join(SETTINGS))
        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
    if !missing || asked == Asked::NotHeld {
        return Ok(asked);
    }
    if settings_in_git(git, root, context)? {
        return Err(SweepError::LostSettings);
    }
    Ok(Asked::NotHeld)
}

/// Restores a missing settings file with all settings at their defaults.
///
/// Leaves an existing file alone. Returns a notice only if this run
/// created the file.
///
/// # Errors
///
/// Returns [`SweepError::MisplacedSettings`] or the errors of [`refuse_lost_settings`],
/// [`SweepError::Settings`] if the path is inaccessible,
/// [`SweepError::SettingsFolder`] if the folder cannot be created,
/// [`SweepError::SettingsWrite`] if the file cannot be written, or
/// [`SweepError::Interrupted`] on cancellation before publication.
pub fn ensure_settings(
    git: &Git,
    root: &Path,
    asked: Asked,
    context: Context<'_>,
) -> Result<Option<Notice>, SweepError> {
    let link = filesystem::broken_link(&root.join(SETTINGS));
    restore_settings(git, root, asked, link, context)
}

/// Restores settings over a broken link only if it is the one the caller saw.
pub(crate) fn restore_settings(
    git: &Git,
    root: &Path,
    asked: Asked,
    link: Option<LinkIdentity>,
    context: Context<'_>,
) -> Result<Option<Notice>, SweepError> {
    check_layout(root)?;
    refuse_lost_settings(git, root, asked, context)?;
    let path = root.join(SETTINGS);
    match fs::metadata(&path) {
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(SweepError::Settings(CheckSettingsError::Unreadable(
                error.to_string(),
            )));
        }
    }

    context.check_interrupt()?;
    let folder = path
        .parent()
        .expect("the settings file should lie in a folder");
    filesystem::make_folders(folder).map_err(SweepError::SettingsFolder)?;
    let restored = filesystem::write_seed(&path, RESTORED_SETTINGS, link, context).map_err(
        |error| match error {
            WriteAtomicError::Interrupted(interrupted) => interrupted.into(),
            error => SweepError::SettingsWrite(error),
        },
    )?;
    Ok(restored.then(|| Notice::SettingsRestore {
        path: SETTINGS.to_owned(),
    }))
}

/// Returns whether HEAD or any Git index stage lists the settings file.
///
/// This checks names without reading blobs, even in a sparse checkout.
/// Returns `false` outside a repository or if Git gives no answer.
///
/// # Errors
///
/// Returns the startup, I/O and cancellation errors of [`Git::run`].
pub fn settings_in_git(
    git: &Git,
    root: &Path,
    context: Context<'_>,
) -> Result<bool, RunChildError> {
    if !git::in_repository(git, root) {
        return Ok(false);
    }
    // The working tree may be missing the entire wiki. Run Git from the
    // nearest existing ancestor, treating every path component literally.
    let folder = root
        .ancestors()
        .find(|folder| fs::metadata(folder).is_ok_and(|metadata| metadata.is_dir()))
        .unwrap_or(root);
    let settings = root.join(SETTINGS);
    let mut pathspec = OsString::from("./");
    pathspec.push(settings.strip_prefix(folder).unwrap_or(&settings));
    // A repository with no commits has no HEAD. If the combined listing
    // fails, retry with the index alone.
    for tree in [Some(OsStr::new("--with-tree=HEAD")), None] {
        let mut args = vec![
            OsStr::new("--no-optional-locks"),
            OsStr::new("--literal-pathspecs"),
            OsStr::new("ls-files"),
            OsStr::new("-z"),
        ];
        args.extend(tree);
        args.extend([OsStr::new("--"), pathspec.as_os_str()]);
        let Some(listing) = git.run(folder, &args, None, context)? else {
            return Ok(false);
        };
        if listing.status.success() {
            return Ok(!listing.stdout.is_empty());
        }
    }
    Ok(false)
}

/// Warns about files and proposed indexes that local Git rules would ignore.
///
/// The walk uses repository rules so clones agree. A user's personal rules
/// can still leave an indexed page out of their commits. Call this check
/// inside a repository. Tracked files and negated matches draw no warning,
/// and a failed probe leaves the check silent.
///
/// # Errors
///
/// Returns [`SweepError::Input`] for an ignore file that is a FIFO,
/// [`SweepError::Git`] for Git startup or pipe failures,
/// [`SweepError::PatternLine`] for a malformed line number after retaining
/// earlier notices, or [`SweepError::Interrupted`] on cancellation.
pub fn untrackable_rows(
    git: &Git,
    root: &Path,
    tree: &Tree,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(), SweepError> {
    let mut payload = Vec::new();
    for folder in &tree.folders {
        git::push_candidate(
            &mut payload,
            folder.path.as_str().as_bytes(),
            INDEX.as_bytes(),
        );
        for file in &folder.files {
            git::push_candidate(&mut payload, b"", file.as_str().as_bytes());
        }
    }
    if payload.is_empty() {
        return Ok(());
    }
    let folders = git::candidate_folders(&payload);
    let include_personal = true;
    git.inputs(root, include_personal, context)?
        .refuse(Input::Ignores, &folders, include_personal)
        .map_err(SweepError::Input)?;

    // Checking the index reads it once per path. First narrow the list to
    // paths that match ignore rules. Git echoes them in the same framing.
    let Some(hits) = git.stdout(root, &PATTERNS_PROBE, Some(payload), context)? else {
        return Ok(());
    };
    // Exit status 1 means no path was ignored.
    let Some(judged) = git
        .run(root, &INDEX_PROBE, Some(hits), context)?
        .filter(|finished| matches!(finished.status.code(), Some(0 | 1)))
    else {
        return Ok(());
    };
    report_ignores(&judged.stdout, notices)
}

/// Reads `git check-ignore -v -z` records. Empty fields are discarded before
/// grouping and an incomplete trailing record is ignored.
fn report_ignores(output: &[u8], notices: &mut Vec<Notice>) -> Result<(), SweepError> {
    let mut fields = output
        .split(|&byte| byte == 0)
        .filter(|field| !field.is_empty());
    while let [Some(source), Some(line), Some(pattern), Some(path)] =
        array::from_fn(|_| fields.next())
    {
        if pattern.starts_with(b"!") {
            continue;
        }
        let path = path.strip_prefix(b"./").unwrap_or(path);
        let line = str::from_utf8(line)
            .ok()
            .and_then(|line| line.parse().ok())
            .ok_or_else(|| {
                SweepError::PatternLine(path::py_repr(Path::new(OsStr::from_bytes(line))))
            })?;
        notices.push(Notice::PathUntrackable {
            path: path.to_vec(),
            source: source.to_vec(),
            line,
            pattern: pattern.to_vec(),
        });
    }
    Ok(())
}
