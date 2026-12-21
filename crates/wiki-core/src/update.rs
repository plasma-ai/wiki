//! The `update` operation, v1's `Wiki.update`: the files a plan of the
//! scope changes, written, or, in its check mode, listed with nothing
//! written; with every notice of the run.
//!
//! The settings are checked and their warnings said, unless the run is
//! the sweep of `new`, which has said them. The scope resolves and the
//! run refuses a scope inside a wiki of its own, a wiki of the legacy
//! layout and a missing settings file git still holds;
//! the scope is walked, the untrackable check runs inside a repository, and
//! a walk that reaches a wiki of its own is refused, and so is an
//! attributes file `git status` reads for the scope that is a FIFO; the
//! clock is read. A writing run of one folder then walks the whole wiki
//! and refuses a name that is not UTF-8 or an index that is no file
//! of its own anywhere in it, which the refresh would meet only after the
//! writes, unless the run is the sweep of `new`, whose pre-flight has
//! refused it and walked the wiki. A writing run restores settings only
//! where the first read found them missing. A missing root is created by
//! that restore and walked again. Otherwise the restore waits until the
//! plan has passed the conflict and hand-edit checks.
//! A check lists the files that would change. A write reports changes
//! only for files it wrote, even where a later write fails. After the
//! writes ([`apply::apply`]) it refreshes the word counts of the whole wiki
//! ([`refresh`]) from the run's own walk of it, as v1 hands its walk on:
//! the walk of the scope where the scope is the whole wiki, and else the
//! walk of the whole wiki made before the writes, which lists the folders
//! and pages they leave, since a write makes no page and no folder. Where
//! that walk failed without a refusal, the refresh walks the tree as it
//! then stands and meets the failure there. The refresh says where it made
//! the cache folder again.
//!
//! A file would change where the plan's text of it is not the text it read,
//! or where its bytes hold a carriage return. v1 reads each file again to
//! tell; the engine reads none again and reports what the plan's one read
//! found. So what it says of a file another process changes after the plan
//! is an outcome under a concurrent edit.
//!
//! `git status`, which the plan reads, is the slowest child of a run on a
//! large wiki, so it starts beside the walk on a thread of its own. The
//! files it reads for the scope are judged before it starts, since a FIFO
//! among them would hold it; a refusal of one waits for the walk, the
//! untrackable check and the refusal of a wiki of its own, so the run
//! reports it where v1 does. Its answer, or its failure, is held until the
//! check of a file edited since its stamp reads it, where v1 runs it, so
//! the failure a run reports is v1's. A walk that fails gives the read up
//! and kills git at once, since v1 never starts it then. A refusal of a
//! conflict marker and a failure of the plan still wait for it, since the
//! plan reads its answer first; v1 never starts it on those paths either.
//! The clock is read once the walk ends, before the wait for git's answer,
//! where v1 reads it after the settings restore and before it runs git; the
//! steps between, which only refuse or restore the settings file, take no
//! stamp. A writing run's restore of the settings file comes after git's
//! answer, where v1's comes before it; the file is one git does not hold,
//! and no file of the plan.

use std::collections::HashSet;
use std::fs;
use std::panic;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;

use crate::apply;
use crate::apply::ApplyError;
use crate::clock;
use crate::conflict;
use crate::conflict::ConflictedError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::counts;
use crate::counts::Counts;
use crate::counts::CountsError;
use crate::edited;
use crate::edited::EditedError;
use crate::edited::Status;
use crate::filesystem;
use crate::git;
use crate::git::Git;
use crate::git::Input;
use crate::merge_driver::MergeDriverError;
use crate::name;
use crate::name::RefuseNestedWikiError;
use crate::name::ResolveNameError;
use crate::notice::Notice;
use crate::plan;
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
use crate::walk;
use crate::walk::Listing;
use crate::walk::Tree;
use crate::walk::WalkError;

/// The failure of [`write()`] and [`check`], where v1 raises.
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
    /// fails; or a missing settings file cannot be restored.
    #[error(transparent)]
    Sweep(SweepError),
    /// The walk of the scope fails.
    #[error(transparent)]
    Walk(WalkError),
    /// A file `git status` reads for the scope is a FIFO, or git cannot be
    /// run to find them.
    #[error(transparent)]
    Attributes(MergeDriverError),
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
    /// A write of the plan fails.
    #[error(transparent)]
    Apply(ApplyError),
    /// The refresh of the word counts after the writes fails.
    #[error(transparent)]
    Counts(CountsError),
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
impl From<MergeDriverError> for UpdateError {
    fn from(error: MergeDriverError) -> Self {
        match error {
            MergeDriverError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Attributes(error),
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

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<ApplyError> for UpdateError {
    fn from(error: ApplyError) -> Self {
        match error {
            ApplyError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Apply(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<CountsError> for UpdateError {
    fn from(error: CountsError) -> Self {
        match error {
            CountsError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Counts(error),
        }
    }
}

/// What a run does with its plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// It lists the files the plan would change.
    Check,
    /// It writes them, and refreshes the word counts.
    Write,
}

/// What the operation that runs a write has done before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Before {
    /// Nothing: the run is `update`'s own, and says the settings warnings
    /// ahead of its other notices.
    Nothing,
    /// The pre-flight of `new`: the settings warnings said, a name that is
    /// not UTF-8 anywhere in the wiki refused, and a missing settings file
    /// restored after git was asked about it.
    Preflight(Asked),
}

/// A plan of a run's scope, with what a write needs beside it.
struct Planned {
    /// The plan, the files edited since their stamps stamped again.
    plan: Plan,
    /// The walk of the whole wiki, as a writing run walked it before the
    /// plan judged it: the walk of the scope where it is the whole wiki, and
    /// else the refusal's walk, where the run made one and it did not fail.
    walked: Option<Tree>,
}

/// Writes each file a plan of the scope `name` of the wiki `listing` lists
/// changes, as v1's `update` does, and returns the files written, each
/// relative to the root, in the order they were written: v1's order, every
/// page and then every index, each folder after the folders below it. An
/// empty name is the whole wiki. `pinned` is the instant `WIKI_FREEZE_TIME`
/// pins, in seconds since the epoch, where it pins one.
///
/// A settings file missing on the first read is restored before applying
/// the plan. The word counts are refreshed after the writes. The run is
/// described at the [module level](self), and each write at
/// [`apply::apply`].
///
/// # Errors
///
/// Returns the first failure of the run, described at [`UpdateError`].
/// The notices emitted before it stay in the [`Run`], and so do the writes
/// made before it: a restored settings file, and each file written before a
/// write that fails or a refresh of the counts that fails.
pub fn write(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<Vec<RelativePath>, UpdateError> {
    let mut notices = Vec::new();
    let result = written(
        listing,
        settings,
        name,
        pinned,
        Before::Nothing,
        None,
        context,
        &mut notices,
    );
    Run { result, notices }
}

/// Writes the scope `name` of the wiki `listing` lists as [`write()`] does,
/// for a run whose pre-flight has said the settings warnings, refused a name
/// that is not UTF-8 anywhere in the wiki and heard `asked` from git about
/// a missing settings file, as v1's `new` runs `update` once it has written
/// its index: the settings are checked again, their warnings are not said
/// again, the name is not refused again, and git is not asked again where
/// it was asked. `walked` is the pre-flight's walk of the whole wiki, where
/// it made one, with each folder the run has made since: the refresh of the
/// counts takes it where the scope is a folder below the root, as v1's
/// takes the walk of `new`.
///
/// # Errors
///
/// Returns the failures of [`write()`], with the notices and the writes made
/// before each.
pub fn write_warned(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    asked: Asked,
    walked: Option<Tree>,
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<Vec<RelativePath>, UpdateError> {
    let mut notices = Vec::new();
    let result = written(
        listing,
        settings,
        name,
        pinned,
        Before::Preflight(asked),
        walked,
        context,
        &mut notices,
    );
    Run { result, notices }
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

/// Refreshes the word counts of the whole wiki `listing` lists once a
/// write's files are written, as v1's `update` does, and returns them:
/// from `walked`, a walk of the whole wiki the run made before its writes,
/// where it holds one, and else from a walk of the tree as it then stands,
/// since only a walk of the whole wiki has listed every file. Each step is
/// [`counts::load_counts`]'s.
///
/// It says where it made the cache folder again, unless the root is no
/// plain folder by then: a refresh through a root replaced since the walk
/// makes nothing.
///
/// # Errors
///
/// Returns the failure of [`counts::load_counts`]. The notices of its walk
/// stay in the [`Run`].
pub fn refresh(
    listing: &mut Listing<'_>,
    walked: Option<&Tree>,
    context: Context<'_>,
) -> Run<Counts, CountsError> {
    let root = listing.root().to_path_buf();
    let recreated = fs::metadata(root.join(counts::CACHE)).is_err();
    let Run {
        result,
        mut notices,
    } = match walked {
        Some(tree) => counts::load_counts(listing, Some(tree), context),
        None => counts::load_counts(&mut listing.relisted(), None, context),
    };
    // A refresh that found the root replaced since the walk made nothing,
    // so the notice waits on a root that still stands.
    let standing = fs::symlink_metadata(&root).is_ok_and(|metadata| metadata.is_dir());
    if result.is_ok() && recreated && standing {
        notices.push(Notice::CacheRestore {
            path: counts::CACHE.to_owned(),
        });
    }
    Run { result, notices }
}

/// Writes the scope as [`write()`] does, and pushes each notice onto
/// `notices` as it is emitted. `handed` is the walk of the whole wiki the
/// operation that runs the write made `before` it, which the refresh of the
/// counts takes where the run's own walks hold none.
#[expect(
    clippy::too_many_arguments,
    reason = "the inputs of a run, what was done before it, and the notices it pushes onto"
)]
fn written(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    pinned: Option<i64>,
    before: Before,
    handed: Option<Tree>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<RelativePath>, UpdateError> {
    let Planned { plan, walked } = planned(
        listing,
        settings,
        name,
        pinned,
        Mode::Write,
        before,
        context,
        notices,
    )?;
    let mut written = Vec::new();
    let result = context.time(
        || Stage::Output,
        || {
            if plan.files().next().is_some() {
                settings.refuse_changed().map_err(UpdateError::Settings)?;
            }
            apply::applied(listing.root(), &plan, context, notices, &mut written)
                .map_err(UpdateError::from)
        },
    );
    drop(plan);
    // Keep the plan's order and all diagnostics. A link's path is the
    // index that must have been written for its notice to hold.
    let completed: HashSet<_> = written.iter().map(RelativePath::as_str).collect();
    notices.retain(|notice| match notice {
        Notice::IndexCreate { path }
        | Notice::PageAdopt { path, .. }
        | Notice::Restamp { path }
        | Notice::LinkAdd { path, .. }
        | Notice::LinkPrune { path, .. }
        | Notice::DescOverwrite { path, .. } => completed.contains(path.as_str()),
        _ => true,
    });
    drop(completed);
    result?;
    let walked = walked.or(handed);
    let Run {
        result,
        notices: counted,
    } = refresh(listing, walked.as_ref(), context);
    notices.extend(counted);
    result?;
    Ok(written)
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
    let Planned { plan, .. } = planned(
        listing,
        settings,
        name,
        pinned,
        Mode::Check,
        Before::Nothing,
        context,
        notices,
    )?;
    Ok(plan.changes().map(|(path, _)| path.clone()).collect())
}

/// Plans the scope `name` as a run in `mode` does, up to the files it
/// changes, and pushes each notice onto `notices` as it is emitted: the
/// settings warnings first, unless the operation that runs it has said them
/// `before`, and the plan's own last of all.
#[expect(
    clippy::too_many_arguments,
    reason = "update and check share planning but differ in preflight and how they use the plan"
)]
fn planned(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    pinned: Option<i64>,
    mode: Mode,
    before: Before,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Planned, UpdateError> {
    let link = filesystem::broken_link(&listing.root().join(SETTINGS));
    // Check every block, then say what the file holds to no effect.
    settings.validate().map_err(UpdateError::Settings)?;
    if before == Before::Nothing {
        notices.extend(settings.warnings().map_err(UpdateError::Settings)?);
    }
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
    let asked = match before {
        Before::Nothing => Asked::NotYet,
        Before::Preflight(asked) => asked,
    };
    let asked = sweep::refuse_lost_settings(git, &root, asked, context)?;
    let policy = settings.timestamp().map_err(UpdateError::Settings)?;
    // A file `git status` reads for the scope that is a FIFO would hold the
    // read of the edits until a writer came, so it is judged before that
    // read starts; v1 judges it after the walk, so a refusal waits for the
    // walk's own refusals and notices.
    if let Err(error) = refuse_irregular_status_inputs(git, &root, &scope, context) {
        walk(listing, &scope, context, notices)?;
        return Err(error.into());
    }
    // Read the files that differ from HEAD beside the walk, and give the
    // read up where the walk fails, as v1 never starts it on that path.
    let abandoned = AtomicBool::new(false);
    let (mut tree, now, status) = thread::scope(|threads| {
        let read = || edited::status(git, &root, &scope, context.with_abandon(&abandoned));
        let worker = thread::Builder::new().spawn_scoped(threads, read);
        let tree = walk(listing, &scope, context, notices)
            .inspect_err(|_| abandoned.store(true, Ordering::Release))?;
        // Read the clock before the wait for git, as v1 reads it before it
        // runs git, so no stamp waits on git's answer.
        let now = clock::utc_now(policy, pinned);
        // If the system cannot start a worker, read git's answer here.
        let status = match worker {
            Ok(worker) => worker
                .join()
                .unwrap_or_else(|payload| panic::resume_unwind(payload)),
            Err(_) => read(),
        };
        Ok::<_, UpdateError>((tree, now, status))
    })?;
    // Refuse a name that is not UTF-8 or an index that is no file of its
    // own anywhere in the wiki before a write of one folder writes, which the
    // refresh of the counts would otherwise meet only after the writes, and
    // keep the walk for that refresh. The resolution of the scope has drawn
    // the fence on this listing, which listed every folder for it, so the
    // walk reads no folder again and says nothing. The pre-flight of `new`
    // has made this refusal for its sweep.
    let mut walked = None;
    if (mode == Mode::Write) && !scope.is_root() && (before == Before::Nothing) {
        walked = context.time(|| Stage::Walk, || listing.refuse_unwalkable(context))?;
    }
    let mut restore = false;
    if mode == Mode::Write {
        // The sweep inside `new` must find the marker that its pre-flight
        // already restored or verified.
        if before == Before::Nothing {
            restore = settings.needs_restore().map_err(UpdateError::Settings)?;
        } else {
            settings.refuse_changed().map_err(UpdateError::Settings)?;
        }
        if !restore {
            sweep::refuse_legacy_layout(&root)?;
        }
        // A root that does not exist yet needs the restore to create it
        // before the planner can see its missing index.
        if tree.folders.is_empty() {
            if restore && scope.is_root() && !root.is_symlink() {
                notices.extend(sweep::restore_settings(git, &root, asked, link, context)?);
                settings.refuse_changed().map_err(UpdateError::Settings)?;
                restore = false;
            }
            *listing = listing.relisted();
            let Run {
                result,
                notices: walked,
            } = context.time(|| Stage::Walk, || listing.walk(&scope, context));
            notices.extend(walked);
            tree = result?;
        }
    }
    if (mode == Mode::Write) && scope.is_root() {
        walked = Some(tree.clone());
    }
    let listed = status.as_ref().map(Status::listed).unwrap_or_default();
    // Plan the scope under one stamp.
    let titles_required = settings.titles_required().map_err(UpdateError::Settings)?;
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
    // A block the plan reports as malformed is left as the plan left it:
    // a stamp written into it can leave a block the next run repairs.
    let malformed: HashSet<&str> = plan
        .notices()
        .iter()
        .filter_map(|notice| match notice {
            Notice::FrontmatterMalformed { path, .. } => Some(path.as_str()),
            _ => None,
        })
        .collect();
    let edited: Vec<_> = edited
        .into_iter()
        .filter(|(_, path)| !malformed.contains(path.as_str()))
        .collect();
    let now = plan.now().to_owned();
    for (position, path) in edited {
        let kept = plan
            .kept_mut(position)
            .expect("the plan should keep the text of a file it found edited");
        let text = kept.text();
        let block = wiki_format::parse_page(text)
            .0
            .expect("a file edited since its stamp should hold a stamped block");
        let restamped = block.restamp_updated(&now).map_err(StampError::from)?;
        let text = format!("{}{}", restamped.as_str(), &text[block.as_str().len()..]);
        kept.stage(text);
        plan.emit(Notice::Restamp {
            path: path.as_str().to_owned(),
        });
    }
    // The plan can drop the scope, or the root can disappear or become
    // a link during the hand-edit check.
    if restore
        && plan.files().next().is_some()
        && fs::symlink_metadata(&root).is_ok_and(|metadata| metadata.is_dir())
    {
        notices.extend(sweep::restore_settings(git, &root, asked, link, context)?);
    }
    notices.extend(plan.notices().iter().cloned());
    Ok(Planned { plan, walked })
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

/// Refuses a file that is a FIFO, or a link to one, that `git status`
/// reads for the scope `scope`, as v1's
/// `_refuse_irregular_status_inputs` does: the `.gitattributes` from the
/// repository's top folder down to the folder of each tracked file of the
/// scope, the repository's `info/attributes` and `info/exclude`, and the
/// user's global files of both kinds. git's read of a FIFO waits for a
/// writer, so the read of the files that differ from HEAD would hang. The
/// tracked files come from the index, which `git ls-files` reads without a
/// look at any attributes, so a folder the walk takes out (excluded,
/// gitignored or a dot folder) is judged too, as is each folder between the
/// scope and a tracked file. Outside a repository nothing is judged.
///
/// # Errors
///
/// Returns [`MergeDriverError::NotFile`] for such a file, the failure of git
/// where it cannot be run, and [`MergeDriverError::Interrupted`] where
/// `context` asks the run to stop.
pub(crate) fn refuse_irregular_status_inputs(
    git: &Git,
    root: &Path,
    scope: &RelativePath,
    context: Context<'_>,
) -> Result<(), MergeDriverError> {
    if !git::in_repository(git, root) {
        return Ok(());
    }
    // The scope goes as `./<path>`, as the read of the edits takes it.
    let pathspec = format!("./{scope}");
    let args = ["--no-optional-locks", "ls-files", "-z", "--", &pathspec];
    let listed = git
        .run(root, &args, None, context)?
        .filter(|finished| finished.status.success());
    // The folders from the root down to the scope, then those holding the
    // scope's tracked files.
    let mut names = vec![scope.as_str().as_bytes()];
    if let Some(listed) = &listed {
        names.extend(
            listed
                .stdout
                .split(|&byte| byte == 0)
                .filter(|entry| !entry.is_empty())
                .map(walk::parent),
        );
    }
    let folders = git::enclosing_folders(names);
    let inputs = git.inputs(root, true, context)?;
    inputs.refuse(Input::Attributes, &folders, true)?;
    inputs.refuse(Input::Ignores, &[] as &[&[u8]], true)?;
    Ok(())
}
