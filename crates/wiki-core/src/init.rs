//! Wiki initialization and the first sweep.
//!
//! For an existing tree, plan the sweep with any missing settings and root
//! index held in memory. A nested wiki, unreadable file or merge conflict
//! then stops setup before its first write. A new tree can only be walked
//! after creating the root.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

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
use crate::context::from_interruptible;
use crate::counts;
use crate::counts::CountsError;
use crate::filesystem;
use crate::filesystem::LinkIdentity;
use crate::filesystem::MakeFoldersError;
use crate::filesystem::WriteAtomicError;
use crate::git::Git;
use crate::link;
use crate::marker::DELIMITER;
use crate::name;
use crate::name::RefuseNestedWikiError;
use crate::notice::Notice;
use crate::obsidian;
use crate::obsidian::ConfigError;
use crate::obsidian::OfflineModeError;
use crate::plan;
use crate::plan::Listed;
use crate::plan::Plan;
use crate::plan::PlanError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::SETTINGS;
use crate::settings::Settings;
use crate::settings::ValidateNameError;
use crate::settings::Violation;
pub use crate::settings::naming::naming_defaults;
use crate::sweep;
use crate::sweep::Asked;
use crate::sweep::SweepError;
use crate::timing::Stage;
use crate::walk;
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::WalkError;

/// A failure to initialize a wiki or run its first sweep.
#[derive(Debug, thiserror::Error)]
pub enum InitError {
    /// `OFFLINE_MODE` holds a value other than `true` or `false`.
    #[error(transparent)]
    Offline(#[from] OfflineModeError),
    /// The wiki uses the legacy layout, Git tracks a missing settings file
    /// or the Git check failed.
    #[error(transparent)]
    Sweep(SweepError),
    /// The settings are unreadable, invalid or changed during setup, or an
    /// external link folder resolves inside the wiki.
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
    /// The root or the settings folder cannot be created.
    #[error(transparent)]
    Folder(#[from] MakeFoldersError),
    /// The settings file or the root index cannot be written.
    #[error(transparent)]
    Write(WriteAtomicError),
    /// The Obsidian template cannot be staged.
    #[error(transparent)]
    Config(ConfigError),
    /// Another writer claimed the root index or settings file during init.
    #[error("Cannot initialize: {name} was made during init.")]
    MadeDuringRun {
        /// The file, below the root.
        name: &'static str,
    },
    /// The tree cannot be listed.
    #[error(transparent)]
    Walk(WalkError),
    /// A folder in the tree declares a wiki of its own.
    #[error(transparent)]
    Nested(#[from] RefuseNestedWikiError),
    /// The first sweep cannot be planned.
    #[error(transparent)]
    Plan(PlanError),
    /// A file contains a merge conflict marker.
    #[error(transparent)]
    Conflicted(#[from] ConflictedError),
    /// A write failed during the first sweep.
    #[error(transparent)]
    Apply(ApplyError),
    /// Word counts could not be refreshed.
    #[error(transparent)]
    Counts(CountsError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(InitError, SweepError, Sweep);
from_interruptible!(InitError, WriteAtomicError, Write);
from_interruptible!(InitError, ConfigError, Config);
from_interruptible!(InitError, WalkError, Walk);
from_interruptible!(InitError, PlanError, Plan);
from_interruptible!(InitError, ApplyError, Apply);
from_interruptible!(InitError, CountsError, Counts);

/// Settings and environment for [`init()`].
#[derive(Debug)]
pub struct InitOptions<'a> {
    /// The name and heading of a new root index.
    pub name: &'a str,
    /// Initial settings if the file is missing. `None` uses [`naming_defaults`].
    pub seed: Option<Vec<(String, Value)>>,
    /// The value of `OFFLINE_MODE`.
    pub offline: Option<&'a OsStr>,
    /// Search directories for named time zones.
    pub tzpath: Vec<PathBuf>,
    /// The instant set by `WIKI_FREEZE_TIME`, in seconds since the Unix epoch.
    pub pinned: Option<i64>,
}

/// Initializes the wiki at the resolved `root` and runs its first sweep.
///
/// # Errors
///
/// Returns the first [`InitError`] encountered during setup or the sweep.
/// The notices emitted before it stay in the [`Run`]. A failed preflight
/// leaves the tree untouched. A later failure leaves earlier writes in place.
///
/// # Panics
///
/// Panics if the chosen instant is outside the range of [`clock::utc_now`].
pub fn init(
    git: &Git,
    root: &Path,
    options: InitOptions<'_>,
    context: Context<'_>,
) -> Run<(), InitError> {
    Run::collect(|notices| {
        obsidian::is_offline(options.offline)?;
        sweep::refuse_legacy_layout(root)?;
        sweep::refuse_lost_settings(git, root, Asked::NotYet, context)?;
        let (settings, settings_file) =
            prepare_settings(root, options.tzpath, options.seed).map_err(InitError::Settings)?;
        let name = options.name;
        if let Some(violation) = settings.name_violation(name)? {
            return Err(InitError::InvalidName {
                name: name.to_owned(),
                violation,
            });
        }
        let policy = settings.timestamp().map_err(InitError::Settings)?;
        let now = clock::utc_now(policy, options.pinned);
        let index = SeedFile::new(root, INDEX);
        let root_text = fs::metadata(&index.path).is_err().then(|| {
            let frontmatter =
                wiki_format::build_frontmatter(name, &now, &now, wiki_format::PLACEHOLDER);
            wiki_format::render_index(name, &frontmatter, &[], "", DELIMITER)
        });

        // Hold walk notices until the settings file exists and its warnings
        // have been emitted. A failed preflight reports neither.
        let mut listing = Listing::from_settings(&settings, git);
        let mut walk_notices = Vec::new();
        let existing_plan = if root.is_dir() {
            Some(plan_tree(
                &mut listing,
                &settings,
                now.clone(),
                root_text.as_deref(),
                context,
                &mut walk_notices,
            )?)
        } else {
            None
        };

        // Check both names before writing either file.
        if root_text.is_some() {
            index.check()?;
        }
        match &settings_file {
            Some(file) => file.check()?,
            None => settings.refuse_changed().map_err(InitError::Settings)?,
        }
        filesystem::make_folders(root)?;
        if let Some(file) = settings_file {
            write_settings(&file, &settings, context)?;
        }
        notices.extend(settings.warnings().map_err(InitError::Settings)?);
        obsidian::seed_template(root, context)?;
        if let Some(text) = root_text {
            settings.refuse_changed().map_err(InitError::Settings)?;
            index.write(&text, context)?;
        }

        // A concurrent writer may already have added files to a new root.
        notices.extend(walk_notices);
        let plan = match existing_plan {
            Some(plan) => plan,
            None => plan_tree(&mut listing, &settings, now, None, context, notices)?,
        };
        settings.refuse_changed().map_err(InitError::Settings)?;
        context
            .time(|| Stage::Output, || apply::apply(root, &plan, context))
            .into_result(notices)?;
        drop(plan);
        counts::load_counts(&mut listing.relisted(), None, context).into_result(notices)?;
        Ok(())
    })
}

/// Validates the existing settings or, if the file is missing, the seed.
fn prepare_settings(
    root: &Path,
    tzpath: Vec<PathBuf>,
    seed: Option<Vec<(String, Value)>>,
) -> Result<(Settings, Option<SeedFile>), CheckSettingsError> {
    let file = SeedFile::new(root, SETTINGS);
    let (settings, file) = match fs::metadata(&file.path) {
        Ok(_) => (Settings::new(root.to_path_buf(), tzpath), None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let seed = seed.unwrap_or_else(naming_defaults);
            let settings = Settings::seeded(root.to_path_buf(), tzpath, seed);
            (settings, Some(file))
        }
        Err(error) => return Err(CheckSettingsError::unreadable(&error)),
    };
    settings.validate()?;
    link::refuse_aliased_link_folders(root, settings.links()?)?;
    Ok((settings, file))
}

fn write_settings(
    file: &SeedFile,
    settings: &Settings,
    context: Context<'_>,
) -> Result<(), InitError> {
    let folder = file.path.parent().expect("the settings file has a parent");
    filesystem::make_folders(folder)?;
    let seed = settings.file().map_err(InitError::Settings)?;
    let mut text = json::dumps(
        &Value::Dict(seed.to_vec()),
        DumpOptions {
            indent: Some(2),
            ..DumpOptions::default()
        },
    );
    text.push('\n');
    file.write(&text, context)
}

/// Keeps the walk's notices and discards the planner's notices.
fn plan_tree(
    listing: &mut Listing<'_>,
    settings: &Settings,
    now: String,
    root_text: Option<&str>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Plan, InitError> {
    let tree = context
        .time(
            || Stage::Walk,
            || listing.walk(&RelativePath::root(), context),
        )
        .into_result(notices)?;
    let root = listing.root();
    name::refuse_enclosed_wiki(root, &tree)?;
    // The walk treats a directory named `_index.md` as an ordinary child.
    // The planner would try to read it as the folder's index.
    for folder in tree.folders.iter().filter(|folder| !folder.index) {
        let index = PathBuf::from(walk::index_path(folder.path.as_str()));
        if fs::metadata(root.join(&index)).is_ok_and(|metadata| metadata.is_dir()) {
            return Err(InitError::Walk(WalkError::IndexNotFile { path: index }));
        }
    }
    let titles_required = settings.titles_required().map_err(InitError::Settings)?;
    let plan = context
        .time(
            || Stage::Read,
            || match root_text {
                Some(text) => plan::plan_unwritten_root(
                    listing,
                    settings,
                    tree,
                    now,
                    titles_required,
                    text,
                    context,
                ),
                None => plan::plan(
                    listing,
                    settings,
                    tree,
                    now,
                    titles_required,
                    &Listed::default(),
                    context,
                ),
            },
        )
        .result?;
    conflict::refuse_conflicted(plan.conflicted())?;
    Ok(plan)
}

/// Only the original dangling link may be replaced, and only while its
/// target is still missing. A vacant name must stay vacant.
struct SeedFile {
    name: &'static str,
    path: PathBuf,
    link: Option<LinkIdentity>,
}

impl SeedFile {
    fn new(root: &Path, name: &'static str) -> Self {
        let path = root.join(name);
        let link = filesystem::broken_link(&path);
        Self { name, path, link }
    }

    fn check(&self) -> Result<(), InitError> {
        if !filesystem::can_seed(&self.path, self.link) {
            return Err(InitError::MadeDuringRun { name: self.name });
        }
        Ok(())
    }

    // The name may have been claimed since the preflight.
    fn write(&self, text: &str, context: Context<'_>) -> Result<(), InitError> {
        if !filesystem::write_seed(&self.path, text.as_bytes(), self.link, context)? {
            return Err(InitError::MadeDuringRun { name: self.name });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::Write as _;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::AtomicBool;

    use test_case::test_case;

    use super::*;

    /// Checks that permission to replace a broken link expires when it changes or resolves.
    #[test_case(false ; "the editor restores the target")]
    #[test_case(true ; "the editor substitutes a different dangling link")]
    fn a_seed_only_replaces_the_original_broken_link(replace: bool) -> anyhow::Result<()> {
        let top = tempfile::TempDir::new()?;
        let root = top.path();
        fs::create_dir(root.join(".wiki"))?;
        let marker = root.join(SETTINGS);
        symlink("mine.json", &marker)?;
        let pending = SeedFile::new(root, SETTINGS);
        pending.check()?;
        if replace {
            let draft = root.join(".wiki/draft");
            symlink("other.json", &draft)?;
            fs::rename(draft, &marker)?;
        } else {
            File::create(root.join(".wiki/mine.json"))?.write_all(b"{}\n")?;
        }
        let stopped = AtomicBool::new(false);
        for result in [
            pending.check(),
            pending.write("seed", Context::new(&stopped)),
        ] {
            assert!(matches!(
                result,
                Err(InitError::MadeDuringRun { name: SETTINGS })
            ));
        }
        if replace {
            assert_eq!(fs::read_link(marker)?, Path::new("other.json"));
        } else {
            assert_eq!(fs::read_link(&marker)?, Path::new("mine.json"));
            assert_eq!(fs::read(marker)?, b"{}\n");
        }
        Ok(())
    }
}
