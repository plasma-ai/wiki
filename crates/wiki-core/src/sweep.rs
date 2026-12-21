//! The checks of a run that plans a sweep of the tree, `update` whether it
//! writes or checks and `lint`: the refusals of a wiki the sweep would run on
//! defaults for, v1's `_refuse_legacy_layout` and `_refuse_lost_settings`,
//! and the note of each indexed path this machine's git ignores, v1's
//! `_warn_untrackable_rows`; and the restore of a missing settings file that
//! a writing run makes after them, v1's `_ensure_settings`.
//!
//! The commands that only read, `read`, `search`, `match` and `map`, make
//! none of these checks, so a wiki either refusal stops stays readable.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::str;

use wiki_pytext::codec;
use wiki_pytext::path;

use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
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
use crate::walk;
use crate::walk::INDEX;
use crate::walk::Tree;

/// The settings file of a wiki of the legacy layout, which no run reads.
const LEGACY_SETTINGS: &str = "_config/settings.json";

/// The text of a restored settings file: every setting at its default.
const RESTORED_SETTINGS: &str = "{}\n";

/// The arguments of the first probe of the untrackable check: the patterns
/// of every ignore file, the user's own excludes file among them, for each
/// path on stdin, each NUL-separated.
const PATTERNS_PROBE: [&str; 5] = [
    "--no-optional-locks",
    "check-ignore",
    "-z",
    "--stdin",
    "--no-index",
];

/// The arguments of the second probe of the untrackable check: the first
/// probe's hits, judged against git's index, so a tracked file is no hit,
/// each with the pattern that matches it.
const INDEX_PROBE: [&str; 5] = ["--no-optional-locks", "check-ignore", "-z", "-v", "--stdin"];

/// What a run has heard from git about a missing settings file: v1 asks
/// once a run (`_settings_in_git` is cached), so a run hands the answer of
/// its first ask to each later refusal and restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// git has not been asked: the file was there at each look.
    NotYet,
    /// git was asked, and does not hold the file.
    NotHeld,
}

/// The failure of a check of a run that plans a sweep, in v1's words.
#[derive(Debug, thiserror::Error)]
pub enum SweepError {
    /// The wiki holds the settings file of the legacy layout, which no run
    /// reads: a sweep would run on defaults and index the legacy folder as
    /// content.
    #[error(
        "Legacy wiki layout. Please perform the following migration:\n  (1) move \
        `_config/` -> `.wiki/` (delete `.wiki/` first if present)\n  (2) run `wiki \
        config`\n  (3) run `wiki update`"
    )]
    LegacyLayout,
    /// The settings file is missing and git still holds it: a sweep would
    /// run on defaults and adopt every page its exclude patterns kept out.
    #[error(
        "{SETTINGS} is missing, but git still holds it. Restore it from git and rerun: \
        the file is recreated with default settings only when git does not hold it."
    )]
    LostSettings,
    /// git cannot be run for a reason other than a missing file (see
    /// [`Git::run`]), or a pipe to it fails.
    #[error(transparent)]
    Git(RunChildError),
    /// An ignore file the untrackable check reads is a FIFO, whose read
    /// would wait for a writer.
    #[error(transparent)]
    Input(IrregularInput),
    /// git numbers the line of a pattern otherwise than in decimal, as
    /// Python's `int` words it: the line as Python's `repr` writes it.
    #[error("invalid literal for int() with base 10: {0}")]
    PatternLine(String),
    /// The settings file cannot be reached for another reason than its
    /// being missing, so a writing run restores nothing.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The folder of a missing settings file cannot be made.
    #[error(transparent)]
    SettingsFolder(MakeFoldersError),
    /// A missing settings file cannot be written.
    #[error(transparent)]
    SettingsWrite(WriteAtomicError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<RunChildError> for SweepError {
    fn from(error: RunChildError) -> Self {
        match error {
            RunChildError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Git(error),
        }
    }
}

/// Refuses a sweep of the wiki at `root` where it holds the settings file
/// of the legacy layout, as v1's `_refuse_legacy_layout` does.
///
/// # Errors
///
/// Returns [`SweepError::LegacyLayout`] where that file is a file, or a link
/// to one.
pub fn refuse_legacy_layout(root: &Path) -> Result<(), SweepError> {
    if fs::metadata(root.join(LEGACY_SETTINGS)).is_ok_and(|metadata| metadata.is_file()) {
        return Err(SweepError::LegacyLayout);
    }
    Ok(())
}

/// Refuses a sweep of the wiki at `root` whose settings file is missing
/// while git holds it, as v1's `_refuse_lost_settings` does: lost, not left
/// out. A missing file git does not hold is one a writing run restores.
///
/// Only a path that holds nothing is a missing file, and git is asked about
/// nothing else: a file that cannot be reached for another reason is the
/// settings check's to report. `asked` is what the run has heard from git
/// already, and git is asked only where the run has not asked it yet; the
/// answer is returned for the run's next refusal or restore.
///
/// # Errors
///
/// Returns [`SweepError::LostSettings`] where git holds the missing file, and
/// the errors of [`settings_in_git`].
pub fn refuse_lost_settings(
    git: &Git,
    root: &Path,
    asked: Asked,
    context: Context<'_>,
) -> Result<Asked, SweepError> {
    match fs::metadata(root.join(SETTINGS)) {
        Err(error) if (error.kind() == io::ErrorKind::NotFound) && (asked == Asked::NotYet) => {
            if settings_in_git(git, root, context)? {
                return Err(SweepError::LostSettings);
            }
            Ok(Asked::NotHeld)
        }
        _ => Ok(asked),
    }
}

/// Restores the settings file of the wiki at `root` where it is missing, as
/// v1's `_ensure_settings` does before a writing run reads its policy: as
/// `{}` and a newline, every setting at its default, with the folder it
/// needs, and returns the notice that says so. A file that is there is left
/// as it is.
///
/// The refusals of a sweep come first again, since a run restores only a
/// file that git does not hold; `asked` is what the run has heard from git
/// already, so a run that has asked does not ask again. Only a path that
/// holds nothing is a missing file: one the file system cannot reach for
/// another reason fails the run, and the write never names the settings
/// file.
///
/// # Errors
///
/// Returns the errors of [`refuse_legacy_layout`] and
/// [`refuse_lost_settings`]; [`SweepError::Settings`] where the file cannot
/// be reached, which says why as v1 does; [`SweepError::SettingsFolder`] and
/// [`SweepError::SettingsWrite`] where its folder cannot be made or the file
/// cannot be written; and [`SweepError::Interrupted`] where `context` asks
/// the run to stop before the file is written.
pub fn ensure_settings(
    git: &Git,
    root: &Path,
    asked: Asked,
    context: Context<'_>,
) -> Result<Option<Notice>, SweepError> {
    let link = filesystem::broken_link(&root.join(SETTINGS));
    restore_settings(git, root, asked, link, context)
}

/// Restores the marker, replacing a broken link only if the run saw that
/// link before reading its policy.
pub(crate) fn restore_settings(
    git: &Git,
    root: &Path,
    asked: Asked,
    link: Option<LinkIdentity>,
    context: Context<'_>,
) -> Result<Option<Notice>, SweepError> {
    refuse_legacy_layout(root)?;
    refuse_lost_settings(git, root, asked, context)?;
    let path = root.join(SETTINGS);
    match fs::metadata(&path) {
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            context.check_interrupt()?;
            let folder = path
                .parent()
                .expect("the settings file should lie in a folder");
            filesystem::make_folders(folder).map_err(SweepError::SettingsFolder)?;
            let bytes = RESTORED_SETTINGS.as_bytes();
            let restored = filesystem::write_seed(&path, bytes, link, context);
            if !restored.map_err(|error| match error {
                WriteAtomicError::Interrupted(interrupted) => interrupted.into(),
                error => SweepError::SettingsWrite(error),
            })? {
                // Another writer supplied the settings.
                return Ok(None);
            }
            Ok(Some(Notice::SettingsRestore {
                path: SETTINGS.to_owned(),
            }))
        }
        Err(error) => Err(SweepError::Settings(CheckSettingsError::Unreadable(
            error
                .raw_os_error()
                .map_or_else(|| error.to_string(), codec::strerror),
        ))),
    }
}

/// Returns whether git holds the settings file of the wiki at `root`, as
/// v1's `_settings_in_git` does: whether HEAD's tree or the index names the
/// path, at any merge stage, whatever a sparse checkout or a flag of the
/// index leaves out of the working tree. No blob is read. False outside a
/// repository and where git gives no answer.
///
/// # Errors
///
/// Returns [`RunChildError`] where git cannot be started for a reason other
/// than a missing file (see [`Git::run`]), where a pipe fails, or where
/// `context` asks the run to stop.
pub fn settings_in_git(
    git: &Git,
    root: &Path,
    context: Context<'_>,
) -> Result<bool, RunChildError> {
    if !git::in_repository(git, root) {
        return Ok(false);
    }
    // git runs in a folder that exists: the root, or the nearest folder
    // above a root the working tree lacks too.
    let folder = root
        .ancestors()
        .find(|folder| fs::metadata(folder).is_ok_and(|metadata| metadata.is_dir()))
        .unwrap_or(root);
    let settings = root.join(SETTINGS);
    let relative = settings.strip_prefix(folder).unwrap_or(&settings);
    // The path goes as a literal `./<path>`, so no name of a folder reads as
    // pathspec magic or as a glob that matches a sibling.
    let mut pathspec = b"./".to_vec();
    pathspec.extend_from_slice(relative.as_os_str().as_bytes());
    let pathspec = OsStr::from_bytes(&pathspec);
    let listing = |with_tree: bool| {
        let mut args = vec![
            OsStr::new("--no-optional-locks"),
            OsStr::new("--literal-pathspecs"),
            OsStr::new("ls-files"),
            OsStr::new("-z"),
        ];
        if with_tree {
            args.push(OsStr::new("--with-tree=HEAD"));
        }
        args.extend([OsStr::new("--"), pathspec]);
        git.run(folder, &args, None, context)
    };
    let mut finished = listing(true)?;
    // A repository without a commit has no tree to lay over the index, and
    // git refuses the listing: the index answers alone.
    if finished
        .as_ref()
        .is_some_and(|finished| !finished.status.success())
    {
        finished = listing(false)?;
    }
    Ok(finished.is_some_and(|finished| finished.status.success() && !finished.stdout.is_empty()))
}

/// Adds to `notices` a `path_untrackable` notice for each path the walk
/// `tree` of the wiki at `root` indexes that this machine's git ignores, as
/// v1's
/// `_warn_untrackable_rows` does: each folder's index, whether it exists or
/// not, and every file the walk keeps.
///
/// The fence reads the repository's own patterns alone, so every clone
/// indexes alike, but a pattern of the user's own excludes file still keeps
/// a file out of their commits: its row would ship where the file cannot.
/// A first probe reads the patterns alone and keeps the hits; a second asks
/// git's index about the hits, so a tracked file is no hit, and names the
/// pattern of each. A probe that fails ends the check with no notice. A hit
/// whose last pattern is a negation is a file git takes back, so it draws
/// none. The caller runs the check inside a repository alone. An ignore file
/// the probes read that is a FIFO, the user's own among them, is refused
/// first.
///
/// # Errors
///
/// Returns [`SweepError::Input`] for such an ignore file, [`SweepError::Git`]
/// where git cannot be started for a reason other than a missing file (see
/// [`Git::run`]) or where a pipe fails,
/// [`SweepError::PatternLine`] where git numbers a line otherwise than in
/// decimal, after the notices of the hits before it, and
/// [`SweepError::Interrupted`] where `context` asks the run to stop.
pub fn untrackable_rows(
    git: &Git,
    root: &Path,
    tree: &Tree,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(), SweepError> {
    // Each path goes as `./<path>`, as the fence's do, so a name that opens
    // with `:` never reads as pathspec magic.
    let mut payload = Vec::new();
    for folder in &tree.folders {
        let index = if folder.path.is_root() {
            INDEX.to_owned()
        } else {
            format!("{}/{INDEX}", folder.path)
        };
        let files = folder.files.iter().map(|file| file.as_str());
        for path in [index.as_str()].into_iter().chain(files) {
            payload.extend_from_slice(b"./");
            payload.extend_from_slice(path.as_bytes());
            payload.push(0);
        }
    }
    if payload.is_empty() {
        return Ok(());
    }
    // An ignore file the probes read that is a FIFO would hold them until a
    // writer came; they read the user's own too.
    let parents = payload
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| walk::parent(entry.strip_prefix(b"./").unwrap_or(entry)));
    let folders = git::enclosing_folders(parents);
    git.inputs(root, true, context)?
        .refuse(Input::Ignores, &folders, true)
        .map_err(SweepError::Input)?;
    // The probe against the index reads the whole index once per path, so
    // the probe of the patterns alone narrows the paths first, and git
    // writes its hits back in the framing of its input.
    let Some(hits) = git
        .run(root, &PATTERNS_PROBE, Some(payload), context)?
        .filter(|finished| finished.status.success())
    else {
        return Ok(());
    };
    let Some(judged) = git
        .run(root, &INDEX_PROBE, Some(hits.stdout), context)?
        .filter(|finished| matches!(finished.status.code(), Some(0 | 1)))
    else {
        return Ok(());
    };
    // `-v -z` frames each hit as its source, its line, its pattern and its
    // path, and an empty field is dropped before the fields are counted off.
    let fields: Vec<&[u8]> = judged
        .stdout
        .split(|&byte| byte == 0)
        .filter(|field| !field.is_empty())
        .collect();
    for &[source, line, pattern, path] in fields.as_chunks::<4>().0 {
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
