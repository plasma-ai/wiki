//! Preview and publication of an update.
//!
//! Both modes walk the requested scope, check for conflicts and restamp
//! hand edits in memory. A write also checks names and indexes outside
//! the scope before publishing changes and refreshing the wiki's counts.

use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::path;

use crate::apply;
use crate::apply::ApplyError;
use crate::conflict::ConflictedError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::counts;
use crate::counts::Counts;
use crate::counts::CountsError;
use crate::edited::EditedError;
use crate::filesystem;
use crate::filesystem::FileId;
use crate::filesystem::LinkIdentity;
use crate::merge_driver::MergeDriverError;
use crate::name;
use crate::name::RefuseNestedWikiError;
use crate::name::ResolveNameError;
use crate::new::Draft;
use crate::notice::Notice;
use crate::plan::Plan;
use crate::plan::PlanError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::SETTINGS;
use crate::settings::Settings;
use crate::stamp::StampError;
use crate::sweep;
use crate::sweep::Asked;
use crate::sweep::SweepError;
use crate::timing::Stage;
use crate::update::survey::Survey;
use crate::walk::Listing;
use crate::walk::Tree;
use crate::walk::WalkError;

mod survey;

pub(crate) use crate::update::survey::refuse_irregular_status_inputs;

/// A failure while checking or writing an update.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// Settings are invalid or changed during the run.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The scope does not resolve to a folder.
    #[error(transparent)]
    Scope(ResolveNameError),
    /// A folder was replaced during the run.
    #[error("Folder {} changed during the run. Check it before rerunning.", path::diagnostic(.path))]
    FolderChanged {
        /// The root or the parent of a new section.
        path: PathBuf,
    },
    /// The scope crosses another wiki.
    #[error(transparent)]
    Nested(#[from] RefuseNestedWikiError),
    /// A layout, settings or Git tracking check fails, or missing settings
    /// cannot be restored.
    #[error(transparent)]
    Sweep(SweepError),
    /// Walking the tree fails.
    #[error(transparent)]
    Walk(WalkError),
    /// A file read by `git status` is a FIFO or the check fails.
    #[error(transparent)]
    Attributes(MergeDriverError),
    /// The plan fails.
    #[error(transparent)]
    Plan(PlanError),
    /// A planned file contains a merge conflict marker.
    #[error(transparent)]
    Conflicted(#[from] ConflictedError),
    /// Git status or the check for hand edits fails.
    #[error(transparent)]
    Edited(EditedError),
    /// An edited file cannot be restamped.
    #[error(transparent)]
    Stamp(#[from] StampError),
    /// A planned write fails.
    #[error(transparent)]
    Apply(ApplyError),
    /// Refreshing word counts after publication fails.
    #[error(transparent)]
    Counts(CountsError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(UpdateError, ResolveNameError, Scope);
from_interruptible!(UpdateError, SweepError, Sweep);
from_interruptible!(UpdateError, WalkError, Walk);
from_interruptible!(UpdateError, MergeDriverError, Attributes);
from_interruptible!(UpdateError, PlanError, Plan);
from_interruptible!(UpdateError, EditedError, Edited);
from_interruptible!(UpdateError, ApplyError, Apply);
from_interruptible!(UpdateError, CountsError, Counts);

/// Updates a folder and returns the root-relative paths written, in order.
///
/// An empty `name` selects the whole wiki. `pinned` fixes the timestamp in
/// seconds since the Unix epoch. [`apply::apply`] describes the write order.
/// The writer reports a change to a link only if it wrote the parent index.
///
/// # Errors
///
/// Returns the first [`UpdateError`]. The [`Run`] retains earlier notices.
/// A failed write or count refresh leaves earlier writes in place, including
/// any restored settings.
pub fn write(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<Vec<RelativePath>, UpdateError> {
    run(listing, settings, Request::Write(name), pinned, context)
}

/// Sweeps the checked parent of a newly published section.
///
/// The draft supplies the result of the settings check. Its preflight
/// already reported settings warnings and may have saved a full walk
/// for word counts in `walked`.
///
/// # Errors
///
/// Returns the errors of [`write()`] and retains earlier writes and notices.
pub fn write_warned(
    listing: &mut Listing<'_>,
    settings: &Settings,
    draft: &Draft,
    walked: Option<Tree>,
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<Vec<RelativePath>, UpdateError> {
    run(
        listing,
        settings,
        Request::Sweep { draft, walked },
        pinned,
        context,
    )
}

/// Lists pending changes in write order without writing any files.
///
/// An empty `name` selects the whole wiki. `pinned` fixes the timestamp in
/// seconds since the Unix epoch. The preview compares the plan with its
/// original reads and includes files needing only line-ending normalization.
///
/// # Errors
///
/// Returns the first [`UpdateError`] with earlier notices in the [`Run`].
/// Proposed changes are reported only after checking conflicts and hand edits.
pub fn check(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<Vec<RelativePath>, UpdateError> {
    run(listing, settings, Request::Check(name), pinned, context)
}

/// Refreshes word counts across the wiki after publication.
///
/// Reuses the full walk from before publication when available. Otherwise
/// a fresh listing includes any folders created since the last walk.
///
/// # Errors
///
/// Returns the errors and notices of [`counts::load_counts`].
pub fn refresh(
    listing: &mut Listing<'_>,
    walked: Option<&Tree>,
    context: Context<'_>,
) -> Run<Counts, CountsError> {
    let cache = listing.root().join(counts::CACHE);
    let missing = !cache.exists();
    let mut run = match walked {
        Some(tree) => counts::load_counts(listing, Some(tree), context),
        None => counts::load_counts(&mut listing.relisted(), None, context),
    };
    // Cache writes are optional. Report a restore only if the directory
    // now exists and the root is still a plain folder.
    if run.result.is_ok() && missing && FileId::folder(listing.root()).is_some() && cache.is_dir() {
        run.notices.push(Notice::CacheRestore {
            path: counts::CACHE.to_owned(),
        });
    }
    run
}

enum Request<'a> {
    Check(&'a str),
    Write(&'a str),
    Sweep {
        draft: &'a Draft,
        walked: Option<Tree>,
    },
}

fn run(
    listing: &mut Listing<'_>,
    settings: &Settings,
    request: Request<'_>,
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<Vec<RelativePath>, UpdateError> {
    Run::collect(|notices| {
        let root_id = FileId::folder(listing.root());
        let link = filesystem::broken_link(&listing.root().join(SETTINGS));
        let (scope, asked) = resolve_scope(listing, settings, &request, root_id, context, notices)?;
        let mut survey = Survey::read(listing, settings, &scope, pinned, context, notices)?;

        let mut write = match request {
            Request::Check(_) => {
                let mut plan = survey.into_plan(listing, settings, context, notices)?;
                notices.extend(plan.take_notices());
                return Ok(plan.changes().map(|(path, _)| path.clone()).collect());
            }
            Request::Write(_) => {
                // Counts cover the whole wiki. Reject bad names and indexes
                // outside the scope before writing anything.
                let walked = if scope.is_root() {
                    None
                } else {
                    context.time(|| Stage::Walk, || listing.refuse_unwalkable(context))?
                };
                let restore = settings
                    .needs_restore()
                    .map_err(UpdateError::Settings)?
                    .then_some(Restore { asked, link });
                Publication {
                    root_id,
                    draft: None,
                    walked,
                    restore,
                }
            }
            Request::Sweep { draft, walked } => {
                // Creation already checked or restored the settings file.
                settings.refuse_changed().map_err(UpdateError::Settings)?;
                Publication {
                    root_id,
                    draft: Some(draft),
                    walked,
                    restore: None,
                }
            }
        };
        write.prepare(
            listing,
            settings,
            &scope,
            &mut survey.tree,
            context,
            notices,
        )?;
        let mut plan = survey.into_plan(listing, settings, context, notices)?;
        let root = listing.root();
        check_folders(root, write.root_id, write.draft)?;
        if let Some(restore) = write.restore
            && plan.files().next().is_some()
            && FileId::folder(root).is_some()
        {
            notices.extend(restore.apply(listing, context)?);
        }
        notices.extend(plan.take_notices());
        let written = publish(root, settings, plan, context, notices)?;
        check_folders(root, write.root_id, write.draft)?;
        refresh(listing, write.walked.as_ref(), context).into_result(notices)?;
        Ok(written)
    })
}

fn resolve_scope(
    listing: &mut Listing<'_>,
    settings: &Settings,
    request: &Request<'_>,
    root_id: Option<FileId>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(RelativePath, Asked), UpdateError> {
    settings.validate().map_err(UpdateError::Settings)?;
    let (scope, asked) = match request {
        Request::Sweep { draft, .. } => {
            check_folders(listing.root(), root_id, Some(draft))?;
            (draft.scope().clone(), draft.asked())
        }
        Request::Check(name) | Request::Write(name) => {
            notices.extend(settings.warnings().map_err(UpdateError::Settings)?);
            let scope = if name.is_empty() {
                RelativePath::root()
            } else {
                name::resolve_folder(listing, name, context).into_result(notices)?
            };
            (scope, Asked::NotYet)
        }
    };
    let root = listing.root();
    name::refuse_enclosing_wiki(root, &scope)?;
    sweep::refuse_legacy_layout(root)?;
    let asked = sweep::refuse_lost_settings(listing.git(), root, asked, context)?;
    Ok((scope, asked))
}

/// The original Git check and broken link, if any, for one settings restore.
struct Restore {
    asked: Asked,
    link: Option<LinkIdentity>,
}

impl Restore {
    fn apply(
        self,
        listing: &Listing<'_>,
        context: Context<'_>,
    ) -> Result<Option<Notice>, SweepError> {
        sweep::restore_settings(
            listing.git(),
            listing.root(),
            self.asked,
            self.link,
            context,
        )
    }
}

/// The directories and full walk a write must preserve across planning.
struct Publication<'a> {
    root_id: Option<FileId>,
    draft: Option<&'a Draft>,
    walked: Option<Tree>,
    restore: Option<Restore>,
}

impl Publication<'_> {
    fn prepare(
        &mut self,
        listing: &mut Listing<'_>,
        settings: &Settings,
        scope: &RelativePath,
        tree: &mut Tree,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<(), UpdateError> {
        let root = listing.root();
        if self.restore.is_none() {
            sweep::refuse_legacy_layout(root)?;
        }
        if tree.folders.is_empty() {
            check_folders(root, self.root_id, self.draft)?;
            // A missing root needs its settings restored before planning
            // can see the missing root index. All other restores wait
            // until the plan passes the conflict and hand-edit checks.
            if let Some(restore) = self
                .restore
                .take_if(|_| scope.is_root() && !root.is_symlink())
            {
                notices.extend(restore.apply(listing, context)?);
                self.root_id = FileId::folder(root);
                settings.refuse_changed().map_err(UpdateError::Settings)?;
            }
            *listing = listing.relisted();
            *tree = context
                .time(|| Stage::Walk, || listing.walk(scope, context))
                .into_result(notices)?;
        }
        if scope.is_root() {
            self.walked = Some(tree.clone());
        }
        Ok(())
    }
}

/// Another checkout can have the same settings and pages at the same path.
fn check_folders(
    root: &Path,
    original: Option<FileId>,
    draft: Option<&Draft>,
) -> Result<(), UpdateError> {
    if original.is_some() && FileId::folder(root) != original {
        return Err(UpdateError::FolderChanged {
            path: root.to_path_buf(),
        });
    }
    if let Some(draft) = draft {
        draft
            .check_parent(root)
            .map_err(|error| UpdateError::FolderChanged { path: error.path })?;
    }
    Ok(())
}

fn publish(
    root: &Path,
    settings: &Settings,
    plan: Plan,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<RelativePath>, UpdateError> {
    let mut written = Vec::new();
    let result = context.time(
        || Stage::Output,
        || {
            if plan.files().next().is_some() {
                settings.refuse_changed().map_err(UpdateError::Settings)?;
            }
            apply::write_changes(root, &plan, context, notices, &mut written)
                .map_err(UpdateError::from)
        },
    );
    drop(plan);
    // Keep diagnostics and preserve plan order even on a partial write.
    let completed: HashSet<_> = written.iter().map(RelativePath::as_str).collect();
    notices.retain(|notice| {
        notice
            .changed_path()
            .is_none_or(|path| completed.contains(path))
    });
    result?;
    Ok(written)
}
