//! The `update` operation, v1's `Wiki.update`, in its check mode: the files
//! a write would change, with every notice of the run, and nothing written.
//!
//! The run keeps v1's order. The settings are checked and their warnings
//! said; the scope resolves; the run refuses a scope inside a wiki of its
//! own, a wiki of the legacy layout and a settings file git still holds;
//! the scope is walked, the untrackable check runs inside a repository, and
//! a walk that reaches a wiki of its own is refused; the plan is made, a
//! file that holds a conflict marker refused, and a file edited since its
//! stamp stamped again; then the plan's notices are said and the files that
//! would change are listed.
//!
//! A file would change where the plan's text of it is not the text it read,
//! or where its bytes hold a carriage return. v1 reads each file again to
//! tell; the engine reads none again and reports what the plan's one read
//! found, so what it says of a file another process changes after the plan
//! is an outcome under a concurrent edit (D8).
//!
//! `git status`, which the plan reads, is the slowest child of a run on a
//! large wiki, so it starts beside the walk on a thread of its own. Its
//! answer, or its failure, is held until the check of a file edited since
//! its stamp reads it, where v1 runs it, so the failure a run reports is
//! v1's. A walk that fails gives the read up and kills git at once, since
//! v1 never starts it then. A refusal of a conflict marker and a failure of
//! the plan still wait for it, since the plan reads its answer first; v1
//! never starts it on those paths either.

use std::panic;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;

use crate::clock;
use crate::conflict;
use crate::conflict::ConflictedError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::edited;
use crate::edited::EditedError;
use crate::edited::Status;
use crate::git;
use crate::name;
use crate::name::RefuseNestedWikiError;
use crate::name::ResolveNameError;
use crate::notice::Notice;
use crate::plan;
use crate::plan::PlanError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::Settings;
use crate::stamp::StampError;
use crate::sweep;
use crate::sweep::SweepError;
use crate::timing::Stage;
use crate::walk::Listing;
use crate::walk::Tree;
use crate::walk::WalkError;

/// The failure of [`check`], where v1 raises.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// A block of the settings fails its check.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The scope names no folder the run can sweep.
    #[error(transparent)]
    Scope(ResolveNameError),
    /// The scope lies inside a wiki of its own, or holds one.
    #[error(transparent)]
    Nested(#[from] RefuseNestedWikiError),
    /// The wiki is of the legacy layout, or has lost a settings file git
    /// still holds, or git cannot be asked which; or the untrackable check
    /// fails.
    #[error(transparent)]
    Sweep(SweepError),
    /// The walk of the scope fails.
    #[error(transparent)]
    Walk(WalkError),
    /// The plan fails.
    #[error(transparent)]
    Plan(PlanError),
    /// A file of the plan holds a merge conflict marker.
    #[error(transparent)]
    Conflicted(#[from] ConflictedError),
    /// The read of the files that differ from HEAD, or the check of a file
    /// edited since its stamp, fails.
    #[error(transparent)]
    Edited(EditedError),
    /// The stamp of a file edited since its stamp cannot be written again.
    #[error(transparent)]
    Stamp(#[from] StampError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<ResolveNameError> for UpdateError {
    fn from(error: ResolveNameError) -> Self {
        match error {
            ResolveNameError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Scope(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<SweepError> for UpdateError {
    fn from(error: SweepError) -> Self {
        match error {
            SweepError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Sweep(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WalkError> for UpdateError {
    fn from(error: WalkError) -> Self {
        match error {
            WalkError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Walk(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<PlanError> for UpdateError {
    fn from(error: PlanError) -> Self {
        match error {
            PlanError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Plan(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<EditedError> for UpdateError {
    fn from(error: EditedError) -> Self {
        match error {
            EditedError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Edited(error),
        }
    }
}

/// Returns the files a write of the scope `name` of the wiki `listing`
/// lists would change, each relative to the root, in v1's order, as v1's
/// `update` with `check` set does: nothing is written. An empty name is the
/// whole wiki. `pinned` is the instant `WIKI_FREEZE_TIME` pins, in seconds
/// since the epoch, where it pins one.
///
/// A file would change where the plan's text of it is not the text it
/// read, or where its bytes hold a carriage return. The run is described at
/// the [module level](self).
///
/// # Errors
///
/// Returns the failure v1 raises first, each described at [`UpdateError`].
/// The notices emitted before it stay in the [`Run`]: those of the plan are
/// emitted once the files that hold a conflict marker are refused and the
/// files edited since their stamps are stamped again.
pub fn check(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<Vec<RelativePath>, UpdateError> {
    let mut notices = Vec::new();
    let result = checked(listing, settings, name, pinned, context, &mut notices);
    Run { result, notices }
}

/// Checks the scope as [`check`] does, and pushes each notice onto
/// `notices` as it is emitted.
fn checked(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    pinned: Option<i64>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<RelativePath>, UpdateError> {
    // Check every block, then say what the file holds to no effect.
    settings.validate().map_err(UpdateError::Settings)?;
    notices.extend(settings.warnings().map_err(UpdateError::Settings)?);
    let scope = if name.is_empty() {
        RelativePath::root()
    } else {
        let Run {
            result,
            notices: resolved,
        } = name::resolve_folder(listing, name, context);
        notices.extend(resolved);
        result?
    };
    let root = listing.root().to_path_buf();
    let git = listing.git();
    name::refuse_enclosing_wiki(&root, &scope)?;
    sweep::refuse_legacy_layout(&root)?;
    sweep::refuse_lost_settings(git, &root, context)?;
    // Read the files that differ from HEAD beside the walk, and give the
    // read up where the walk fails, as v1 never starts it on that path.
    let abandoned = AtomicBool::new(false);
    let (walked, status) = thread::scope(|threads| {
        let status =
            threads.spawn(|| edited::status(git, &root, &scope, context.with_abandon(&abandoned)));
        let walked = walk(listing, &scope, context, notices);
        if walked.is_err() {
            abandoned.store(true, Ordering::Release);
        }
        let status = status
            .join()
            .unwrap_or_else(|payload| panic::resume_unwind(payload));
        (walked, status)
    });
    let tree = walked?;
    let listed = status.as_ref().map(Status::listed).unwrap_or_default();
    // Plan the scope under one stamp.
    let policy = settings.timestamp().map_err(UpdateError::Settings)?;
    let titles_required = settings.titles_required().map_err(UpdateError::Settings)?;
    let now = clock::utc_now(policy, pinned);
    let Run {
        result,
        notices: emitted,
    } = context.time(
        || Stage::Read,
        || {
            plan::plan(
                listing,
                settings,
                tree,
                now,
                titles_required,
                &listed,
                context,
            )
        },
    );
    notices.extend(emitted);
    let mut plan = result?;
    conflict::refuse_conflicted(plan.conflicted())?;
    // Stamp again each file edited since its stamp, as a write would.
    let status = status?;
    let edited = context.time(
        || Stage::Rules,
        || edited::edited_since_stamp(git, &root, &plan, &status, policy, context),
    )?;
    let now = plan.now().to_owned();
    for (position, path) in edited {
        let kept = plan
            .kept_mut(position)
            .expect("the plan should keep the text of a file it found edited");
        let text = kept.text();
        let lines: Vec<&str> = text.split('\n').collect();
        let (block, _) = wiki_format::extract_frontmatter(&lines)
            .expect("a file edited since its stamp should hold a stamped block");
        let restamped = block.restamp_updated(&now).map_err(StampError::from)?;
        let text = format!("{}{}", restamped.as_str(), &text[block.as_str().len()..]);
        kept.stage(text);
        plan.emit(Notice::Restamp {
            path: path.as_str().to_owned(),
        });
    }
    notices.extend(plan.notices().iter().cloned());
    Ok(plan.changes().map(|(path, _)| path.clone()).collect())
}

/// Walks the scope as `update` does, and pushes each notice onto `notices`
/// as it is emitted: the walk, the untrackable check inside a repository,
/// and the refusal of a walk that reaches a wiki of its own.
fn walk(
    listing: &mut Listing<'_>,
    scope: &RelativePath,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Tree, UpdateError> {
    let Run {
        result,
        notices: walked,
    } = context.time(|| Stage::Walk, || listing.walk(scope, context));
    notices.extend(walked);
    let tree = result?;
    let root = listing.root();
    let git = listing.git();
    if git::in_repository(git, root) {
        sweep::untrackable_rows(git, root, &tree, context, notices)?;
    }
    name::refuse_enclosed_wiki(root, &tree)?;
    Ok(tree)
}
