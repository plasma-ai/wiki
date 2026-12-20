//! Initialize a wiki and generate its indexes, in the same order as
//! `Wiki.init` in v1.
//!
//! Check `OFFLINE_MODE`, the wiki layout and any missing settings that git
//! still tracks. Validate the existing settings or the proposed seed, then
//! check link folder aliases and the root name. For an existing tree, plan
//! the sweep before writing anything. Hold the proposed root index in memory
//! so an unreadable index or a merge conflict leaves the tree untouched.
//!
//! Check for a root index or settings file created during planning, then
//! create missing files with [`filesystem::write_new`] to catch later races.
//! Write the settings before emitting their warnings, then seed the Obsidian
//! config and write the root index. A new tree can now be walked and planned.
//! Emit walk notices after settings warnings and discard plan notices as v1
//! does. Apply the plan with a single timestamp and refresh word counts last.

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
use crate::filesystem::LinkIdentity;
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
    /// Another writer claimed the root index or settings file during init.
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
    /// The refresh of the word counts fails.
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
/// The notices emitted before it stay in the [`Run`]. A failed preflight
/// leaves the tree untouched. A later failure leaves earlier writes in place.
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
    // Only a link that stays broken may give way to the seed.
    let settings_link = filesystem::broken_link(&path);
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
    let index_link = filesystem::broken_link(&index);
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
    refuse_made_during_run(
        root,
        [
            (root_text.is_some(), INDEX, index_link),
            (seed.is_some(), SETTINGS, settings_link),
        ],
    )?;
    if seed.is_none() {
        settings.refuse_changed().map_err(InitError::Settings)?;
    }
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
        write_seed(root, SETTINGS, &text, settings_link, context)?;
    }
    notices.extend(settings.warnings().map_err(InitError::Settings)?);
    obsidian::seed_template(root, context)?;
    if let Some(text) = &root_text {
        settings.refuse_changed().map_err(InitError::Settings)?;
        write_seed(root, INDEX, text, index_link, context)?;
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
    settings.refuse_changed().map_err(InitError::Settings)?;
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

/// Refuses a new index or settings file that appeared while planning,
/// before writing any part of the wiki.
fn refuse_made_during_run(
    root: &Path,
    files: [(bool, &'static str, Option<LinkIdentity>); 2],
) -> Result<(), InitError> {
    for (held, name, link) in files {
        if held && !filesystem::can_seed(&root.join(name), link) {
            return Err(InitError::MadeDuringRun { name });
        }
    }
    Ok(())
}

/// A file can appear after the preflight too. Only replace an entry that
/// stood before the run, such as a broken settings link.
fn write_seed(
    root: &Path,
    name: &'static str,
    text: &str,
    link: Option<LinkIdentity>,
    context: Context<'_>,
) -> Result<(), InitError> {
    let path = root.join(name);
    if !filesystem::write_seed(&path, text.as_bytes(), link, context)? {
        return Err(InitError::MadeDuringRun { name });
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
            ([(true, INDEX, None), (true, SETTINGS, None)], Some(INDEX)),
            (
                [(false, INDEX, None), (true, SETTINGS, None)],
                Some(SETTINGS),
            ),
            ([(false, INDEX, None), (false, SETTINGS, None)], None),
        ] {
            let refused = refuse_made_during_run(root, files).map_err(|error| error.to_string());
            let made = made.map_or(Ok(()), |name| {
                Err(format!("Cannot initialize: {name} was made during init."))
            });
            assert_eq!(refused, made, "{files:?}");
        }
        // A writer that wins the race after preflight keeps its entry too.
        let stopped = std::sync::atomic::AtomicBool::new(false);
        for name in [INDEX, SETTINGS] {
            let result = write_seed(root, name, "seed", None, Context::new(&stopped));
            assert!(matches!(result, Err(InitError::MadeDuringRun { name: made }) if made == name));
        }
        assert_eq!(fs::read_to_string(root.join(INDEX))?, "# Mine\n");
        assert_eq!(fs::read_link(root.join(SETTINGS))?, Path::new("gone.json"));
        fs::remove_file(root.join(INDEX))?;
        let link = filesystem::broken_link(&root.join(SETTINGS));
        let pending = [(true, INDEX, None), (true, SETTINGS, link)];
        refuse_made_during_run(root, pending)?;
        // An editor can supply the link's target or replace the link itself.
        fs::write(root.join(".wiki/gone.json"), "{}\n")?;
        for replace in [false, true] {
            if replace {
                fs::remove_file(root.join(SETTINGS))?;
                fs::write(root.join(SETTINGS), "{}\n")?;
            }
            for result in [
                refuse_made_during_run(root, pending),
                write_seed(root, SETTINGS, "seed", link, Context::new(&stopped)),
            ] {
                assert!(matches!(
                    result,
                    Err(InitError::MadeDuringRun { name: SETTINGS })
                ));
                assert_eq!(fs::read_to_string(root.join(SETTINGS))?, "{}\n");
                assert_eq!(root.join(SETTINGS).is_symlink(), !replace);
            }
        }
        Ok(())
    }
}
