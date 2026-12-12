//! The `init` operation, v1's `Wiki.init`: a wiki's root, its settings file,
//! the staged Obsidian config and the root index, written, and the tree
//! below the root swept into indexes.
//!
//! The run keeps v1's order, so the first refusal a tree trips is v1's.
//! `OFFLINE_MODE` is checked; a wiki of the legacy layout, and a settings
//! file git still holds that is missing, are refused; the settings are the
//! file where one stands, and else the seed the run is about to write,
//! checked before anything is written, with the link folders an alias leads
//! back into the root; and the name is held to the naming policy. Every
//! file the run reads is read before anything is written, so a refused run
//! leaves the tree as it was: the tree is walked, an index that is a folder,
//! which the sweep cannot read, is refused, and the sweep is planned, with
//! the root index the run writes held in memory, and a file that holds a
//! conflict marker refused; a root not made yet holds no tree, and is
//! walked and planned once it is made. The word-count cache is read, and a
//! root index or settings file the run holds to write that was made while
//! it read the tree is refused, never written over. Only then are the root
//! and the settings file written and the settings
//! warnings said, and the walk's notices after them. The staged config is
//! seeded, the root index written where there is none, and the plan written
//! under the one stamp of the run. The notices of the plan are not said, as
//! v1 drops them. The word counts are refreshed last.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::codec;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Value;
use wiki_pytext::repr;

use crate::apply;
use crate::apply::ApplyError;
use crate::clock;
use crate::conflict;
use crate::conflict::ConflictedError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::counts;
use crate::counts::CountsError;
use crate::filesystem;
use crate::filesystem::MakeFoldersError;
use crate::filesystem::WriteAtomicError;
use crate::git::Git;
use crate::link;
use crate::marker::DELIMITER;
use crate::notice::Notice;
use crate::obsidian;
use crate::obsidian::ConfigError;
use crate::obsidian::OfflineModeError;
use crate::plan;
use crate::plan::Listed;
use crate::plan::PlanError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::SETTINGS;
use crate::settings::Settings;
use crate::settings::ValidateNameError;
use crate::settings::Violation;
use crate::sweep;
use crate::sweep::Asked;
use crate::sweep::SweepError;
use crate::timing::Stage;
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::PatternSource;
use crate::walk::WalkError;

/// The desc of a new root index, which the author fills in.
const PLACEHOLDER_DESC: &str = "...";

/// The failure of [`init()`], where v1 raises, in v1's words.
#[derive(Debug, thiserror::Error)]
pub enum InitError {
    /// `OFFLINE_MODE` holds a value other than `true` or `false`.
    #[error(transparent)]
    Offline(#[from] OfflineModeError),
    /// The wiki is of the legacy layout, or has lost a settings file git
    /// still holds, or git cannot be asked which.
    #[error(transparent)]
    Sweep(SweepError),
    /// A block of the settings fails its check, or a link folder is one an
    /// alias leads back into the root.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The name breaks the naming policy.
    #[error("Invalid wiki name {}: {violation}", repr::py_repr(.name))]
    InvalidName {
        /// The name.
        name: String,
        /// The rule it breaks.
        violation: Violation,
    },
    /// The naming policy cannot judge the name.
    #[error(transparent)]
    Name(#[from] ValidateNameError),
    /// The root or the settings folder cannot be made.
    #[error(transparent)]
    Folder(#[from] MakeFoldersError),
    /// The settings file or the root index cannot be written.
    #[error(transparent)]
    Write(WriteAtomicError),
    /// The staged config cannot be seeded.
    #[error(transparent)]
    Config(ConfigError),
    /// A root index or settings file the run holds to write was made while
    /// it read the tree.
    #[error("Cannot initialize: {name} was made during init.")]
    MadeDuringRun {
        /// The file, below the root.
        name: &'static str,
    },
    /// The walk of the tree fails.
    #[error(transparent)]
    Walk(WalkError),
    /// The plan of the tree fails.
    #[error(transparent)]
    Plan(PlanError),
    /// A file of the tree holds a merge conflict marker.
    #[error(transparent)]
    Conflicted(#[from] ConflictedError),
    /// A write of the plan fails.
    #[error(transparent)]
    Apply(ApplyError),
    /// The word-count cache holds an integer Python does not read, or the
    /// refresh of the word counts fails.
    #[error(transparent)]
    Counts(CountsError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<SweepError> for InitError {
    fn from(error: SweepError) -> Self {
        match error {
            SweepError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Sweep(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WriteAtomicError> for InitError {
    fn from(error: WriteAtomicError) -> Self {
        match error {
            WriteAtomicError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Write(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<ConfigError> for InitError {
    fn from(error: ConfigError) -> Self {
        match error {
            ConfigError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Config(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WalkError> for InitError {
    fn from(error: WalkError) -> Self {
        match error {
            WalkError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Walk(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<PlanError> for InitError {
    fn from(error: PlanError) -> Self {
        match error {
            PlanError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Plan(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<ApplyError> for InitError {
    fn from(error: ApplyError) -> Self {
        match error {
            ApplyError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Apply(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<CountsError> for InitError {
    fn from(error: CountsError) -> Self {
        match error {
            CountsError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Counts(error),
        }
    }
}

/// What a run of [`init()`] is given besides its root.
#[derive(Debug)]
pub struct InitOptions<'a> {
    /// The root index's name, its heading too.
    pub name: &'a str,
    /// The keys and values of the settings file to write where none
    /// stands, the default naming block where `None`.
    pub seed: Option<Vec<(String, Value)>>,
    /// The value of `OFFLINE_MODE`.
    pub offline: Option<&'a OsStr>,
    /// The folders a named zone's file is looked for in.
    pub tzpath: Vec<PathBuf>,
    /// The instant `WIKI_FREEZE_TIME` pins, in seconds since the epoch,
    /// where it pins one.
    pub pinned: Option<i64>,
}

/// Initializes the wiki at `root`, a resolved path, as v1's `init` does: the
/// run is described at the [module level](self).
///
/// # Errors
///
/// Returns the failure v1 raises first, each described at [`InitError`].
/// The notices emitted before it stay in the [`Run`]. A refusal comes before
/// the first write; a write that fails leaves the files written before it.
pub fn init(
    git: &Git,
    root: &Path,
    options: InitOptions<'_>,
    context: Context<'_>,
) -> Run<(), InitError> {
    let mut notices = Vec::new();
    let result = initialized(git, root, options, context, &mut notices);
    Run { result, notices }
}

/// Returns the default naming block, as v1 seeds it so the settings a user
/// may change are found in the file.
pub fn naming_defaults() -> Vec<(String, Value)> {
    let defaults = [
        ("validate", Value::List(Vec::new())),
        ("allow", Value::Str(String::new())),
        ("deny", Value::Str(String::new())),
        ("pattern", Value::Null),
        ("min_length", Value::Null),
        ("max_length", Value::Null),
        ("leading_digits", Value::Bool(true)),
        ("reserved", Value::List(Vec::new())),
    ];
    let naming = defaults
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect();
    vec![("naming".to_owned(), Value::Dict(naming))]
}

/// Initializes the wiki as [`init()`] does, and pushes each notice onto
/// `notices` as it is emitted.
fn initialized(
    git: &Git,
    root: &Path,
    options: InitOptions<'_>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(), InitError> {
    // Check OFFLINE_MODE before anything is written, so a bad value never
    // strands a half-made wiki that a second run passes by.
    obsidian::is_offline(options.offline)?;
    sweep::refuse_legacy_layout(root)?;
    sweep::refuse_lost_settings(git, root, Asked::NotYet, context)?;
    // The settings are the file's where it stands, and else the seed's,
    // checked before the seed is written. Only a path that holds nothing is
    // a missing file: one the filesystem cannot reach is never seeded over.
    let path = root.join(SETTINGS);
    // Whether an entry stands at the settings file's name, a broken link
    // among them, for the probe before the writes.
    let settings_stood = fs::symlink_metadata(&path).is_ok();
    let (settings, seed) = match fs::metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let seed = options.seed.unwrap_or_else(naming_defaults);
            let settings = Settings::seeded(root.to_path_buf(), options.tzpath, seed.clone());
            (settings, Some(seed))
        }
        Err(error) => {
            return Err(InitError::Settings(CheckSettingsError::Unreadable(
                error
                    .raw_os_error()
                    .map_or_else(|| error.to_string(), codec::strerror),
            )));
        }
        Ok(_) => (Settings::new(root.to_path_buf(), options.tzpath), None),
    };
    settings.validate().map_err(InitError::Settings)?;
    let folders = settings.links().map_err(InitError::Settings)?;
    link::refuse_aliased_link_folders(root, folders).map_err(InitError::Settings)?;
    if let Some(violation) = settings.name_violation(options.name)? {
        return Err(InitError::InvalidName {
            name: options.name.to_owned(),
            violation,
        });
    }
    let policy = settings.timestamp().map_err(InitError::Settings)?;
    let now = clock::utc_now(policy, options.pinned);
    let titles_required = settings.titles_required().map_err(InitError::Settings)?;
    // The root index a new wiki gets, held until the writes.
    let index = root.join(INDEX);
    let index_stood = fs::symlink_metadata(&index).is_ok();
    let root_text = fs::metadata(&index).is_err().then(|| {
        let frontmatter =
            wiki_format::build_frontmatter(options.name, &now, &now, PLACEHOLDER_DESC);
        wiki_format::render_index(options.name, &frontmatter, &[], "", DELIMITER)
    });
    // Walk and plan the tree before anything is written, so a tree the
    // sweep refuses, for an index the walk refuses, a file the plan cannot
    // read or a conflict marker, leaves the tree as it was. The plan reads
    // the root index from memory, and a root not made yet holds no tree. The
    // walk's notices wait for the settings warnings, which lead; the plan's
    // are not said, as v1 drops them.
    let mut listing = Listing::new(root.to_path_buf(), PatternSource::Settings(&settings), git);
    let early = if root.is_dir() {
        let Run {
            result,
            notices: walked,
        } = context.time(
            || Stage::Walk,
            || listing.walk(&RelativePath::root(), context),
        );
        let tree = result?;
        // An index that is a folder passes the walk, but the plan reads the
        // index of every folder walked, so it is refused here, in the
        // sweep's words.
        for folder in tree.folders.iter().filter(|folder| !folder.index) {
            let index = PathBuf::from(folder.path.as_str()).join(INDEX);
            if fs::metadata(root.join(&index)).is_ok_and(|metadata| metadata.is_dir()) {
                return Err(InitError::Walk(WalkError::IndexNotFile { path: index }));
            }
        }
        let Run { result, .. } = context.time(
            || Stage::Read,
            || match &root_text {
                Some(text) => plan::plan_unwritten_root(
                    &mut listing,
                    &settings,
                    tree,
                    now.clone(),
                    titles_required,
                    text,
                    context,
                ),
                None => plan::plan(
                    &mut listing,
                    &settings,
                    tree,
                    now.clone(),
                    titles_required,
                    &Listed::default(),
                    context,
                ),
            },
        );
        let plan = result?;
        conflict::refuse_conflicted(plan.conflicted())?;
        Some((plan, walked))
    } else {
        None
    };
    // The refresh of the word counts after the writes reads the cache, so a
    // cache it refuses is refused here, before the writes.
    counts::read_cache(root)?;
    // An entry that stood before the run, such as a broken link, was not
    // made during it.
    refuse_made_during_run(
        root,
        [
            (root_text.is_some() && !index_stood, INDEX),
            (seed.is_some() && !settings_stood, SETTINGS),
        ],
    )?;
    // Write the root and the settings file, the root's marker; the warnings
    // then name a file that stands.
    filesystem::make_folders(root)?;
    if let Some(seed) = seed {
        let folder = path
            .parent()
            .expect("the settings file should lie in a folder");
        filesystem::make_folders(folder)?;
        let mut text = json::dumps(
            &Value::Dict(seed),
            DumpOptions {
                indent: Some(2),
                ..DumpOptions::default()
            },
        );
        text.push('\n');
        filesystem::write_atomic(&path, text.as_bytes(), context)?;
    }
    notices.extend(settings.warnings().map_err(InitError::Settings)?);
    obsidian::seed_template(root, context)?;
    if let Some(text) = &root_text {
        filesystem::write_atomic(&index, text.as_bytes(), context)?;
    }
    // Sweep the whole tree under the run's stamp: a root this run made is
    // planned now, with nothing in it to refuse.
    let plan = match early {
        Some((plan, walked)) => {
            notices.extend(walked);
            plan
        }
        None => {
            let Run {
                result,
                notices: walked,
            } = context.time(
                || Stage::Walk,
                || listing.walk(&RelativePath::root(), context),
            );
            notices.extend(walked);
            let tree = result?;
            let Run { result, .. } = context.time(
                || Stage::Read,
                || {
                    plan::plan(
                        &mut listing,
                        &settings,
                        tree,
                        now,
                        titles_required,
                        &Listed::default(),
                        context,
                    )
                },
            );
            result?
        }
    };
    let Run {
        result,
        notices: applied,
    } = context.time(|| Stage::Output, || apply::apply(root, &plan, context));
    notices.extend(applied);
    result?;
    drop(plan);
    let Run {
        result,
        notices: counted,
    } = counts::load_counts(&mut listing.relisted(), None, context);
    notices.extend(counted);
    result?;
    Ok(())
}

/// Refuses each of `files`, whether the run holds it to write where nothing
/// stood before the run, and its name below `root`, that the run holds and
/// that stands there now: the plan holds the root index the run writes, so
/// the check for a concurrent edit cannot see one made while the run read
/// the tree, and the user's file is never written over.
fn refuse_made_during_run(root: &Path, files: [(bool, &'static str); 2]) -> Result<(), InitError> {
    for (held, name) in files {
        if held && fs::symlink_metadata(root.join(name)).is_ok() {
            return Err(InitError::MadeDuringRun { name });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::child::RunChildError;

    /// Checks that an interrupt from any step of a run becomes the run's
    /// own, and that any other failure of a step keeps its step's variant.
    #[test]
    fn an_interrupt_from_any_step_is_the_runs_own() {
        let git = || WalkError::Git(RunChildError::Io(io::Error::other("no git")));
        let write = || WriteAtomicError::Write {
            error: io::Error::other("no room"),
        };
        let stopped = [
            InitError::from(SweepError::Interrupted(Interrupted)),
            InitError::from(WriteAtomicError::Interrupted(Interrupted)),
            InitError::from(ConfigError::Interrupted(Interrupted)),
            InitError::from(WalkError::Interrupted(Interrupted)),
            InitError::from(PlanError::Interrupted(Interrupted)),
            InitError::from(ApplyError::Interrupted(Interrupted)),
            InitError::from(CountsError::Interrupted(Interrupted)),
        ];
        for error in stopped {
            assert!(matches!(error, InitError::Interrupted(_)), "{error:?}");
        }
        assert!(matches!(
            InitError::from(SweepError::LegacyLayout),
            InitError::Sweep(_)
        ));
        assert!(matches!(InitError::from(write()), InitError::Write(_)));
        assert!(matches!(
            InitError::from(ConfigError::Write(write())),
            InitError::Config(_)
        ));
        assert!(matches!(InitError::from(git()), InitError::Walk(_)));
        assert!(matches!(
            InitError::from(PlanError::Walk(git())),
            InitError::Plan(_)
        ));
        assert!(matches!(
            InitError::from(ApplyError::Write(write())),
            InitError::Apply(_)
        ));
        assert!(matches!(
            InitError::from(CountsError::Walk(git())),
            InitError::Counts(_)
        ));
    }

    /// Checks that a root index or settings file the run holds to write is
    /// refused where one stands, a broken link among them, and that a file
    /// the run does not hold is not.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files another writer makes"
    )]
    fn a_file_made_during_the_run_is_refused() -> anyhow::Result<()> {
        let top = tempfile::TempDir::new()?;
        let root = top.path();
        fs::create_dir(root.join(".wiki"))?;
        fs::write(root.join(INDEX), "# Mine\n")?;
        std::os::unix::fs::symlink("gone.json", root.join(SETTINGS))?;
        for (files, made) in [
            ([(true, INDEX), (true, SETTINGS)], Some(INDEX)),
            ([(false, INDEX), (true, SETTINGS)], Some(SETTINGS)),
            ([(false, INDEX), (false, SETTINGS)], None),
        ] {
            let refused = refuse_made_during_run(root, files).map_err(|error| error.to_string());
            let made = made.map_or(Ok(()), |name| {
                Err(format!("Cannot initialize: {name} was made during init."))
            });
            assert_eq!(refused, made, "{files:?}");
        }
        fs::remove_file(root.join(INDEX))?;
        assert!(refuse_made_during_run(root, [(true, INDEX), (false, SETTINGS)]).is_ok());
        Ok(())
    }
}
