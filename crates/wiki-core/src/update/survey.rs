//! The scoped walk and Git status used to plan an update.

use std::collections::HashSet;
use std::iter;
use std::panic;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;

use crate::clock;
use crate::conflict;
use crate::context::Context;
use crate::edited;
use crate::edited::EditedError;
use crate::edited::Status;
use crate::git;
use crate::git::Git;
use crate::git::Input;
use crate::merge_driver::MergeDriverError;
use crate::name;
use crate::notice::Notice;
use crate::plan;
use crate::plan::Plan;
use crate::plan::Position;
use crate::relative::RelativePath;
use crate::settings::Settings;
use crate::settings::TimestampPolicy;
use crate::stamp::StampError;
use crate::sweep;
use crate::timing::Stage;
use crate::update::UpdateError;
use crate::walk;
use crate::walk::Listing;
use crate::walk::Tree;

/// A walk with its timestamp and a deferred result from Git.
pub(super) struct Survey<'a> {
    pub(super) tree: Tree,
    policy: &'a TimestampPolicy,
    now: String,
    status: Result<Status, EditedError>,
}

impl<'a> Survey<'a> {
    /// Runs Git alongside the walk, keeping walk failures and notices first.
    pub(super) fn read(
        listing: &mut Listing<'_>,
        settings: &'a Settings,
        scope: &RelativePath,
        pinned: Option<i64>,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<Self, UpdateError> {
        let policy = settings.timestamp().map_err(UpdateError::Settings)?;
        let git = listing.git();
        let root = listing.root().to_path_buf();
        // A FIFO in Git's inputs would block the worker. Detect it before
        // starting Git but report it only after the walk's own diagnostics.
        if let Err(error) = refuse_irregular_status_inputs(git, &root, scope, context) {
            walk_scope(listing, scope, context, notices)?;
            return Err(error.into());
        }

        let abandoned = AtomicBool::new(false);
        thread::scope(|threads| {
            let read = || edited::status(git, &root, scope, context.with_abandon(&abandoned));
            let worker = thread::Builder::new().spawn_scoped(threads, read);
            let tree = walk_scope(listing, scope, context, notices)
                .inspect_err(|_| abandoned.store(true, Ordering::Release))?;
            // The stamp must not depend on how long we wait for Git.
            let now = clock::utc_now(policy, pinned);
            let status = match worker {
                Ok(worker) => worker
                    .join()
                    .unwrap_or_else(|payload| panic::resume_unwind(payload)),
                Err(_) => read(),
            };
            Ok(Self {
                tree,
                policy,
                now,
                status,
            })
        })
    }

    pub(super) fn into_plan(
        self,
        listing: &mut Listing<'_>,
        settings: &Settings,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<Plan, UpdateError> {
        // Git decides which extra texts to keep, but a planning error or
        // merge conflict takes precedence over a failed status command.
        let listed = self.status.as_ref().map(Status::listed).unwrap_or_default();
        let titles_required = settings.titles_required().map_err(UpdateError::Settings)?;
        let mut plan = context
            .time(
                || Stage::Read,
                || {
                    plan::plan(
                        listing,
                        settings,
                        self.tree,
                        self.now,
                        titles_required,
                        &listed,
                        context,
                    )
                },
            )
            .into_result(notices)?;
        conflict::refuse_conflicted(plan.conflicted())?;
        let status = self.status?;
        let edited = context.time(
            || Stage::Rules,
            || {
                edited::edited_since_stamp(
                    listing.git(),
                    listing.root(),
                    &plan,
                    &status,
                    self.policy,
                    context,
                )
            },
        )?;
        restamp_edited(&mut plan, edited)?;
        Ok(plan)
    }
}

fn walk_scope(
    listing: &mut Listing<'_>,
    scope: &RelativePath,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Tree, UpdateError> {
    let tree = context
        .time(|| Stage::Walk, || listing.walk(scope, context))
        .into_result(notices)?;
    let root = listing.root();
    let git = listing.git();
    if git::in_repository(git, root) {
        sweep::untrackable_rows(git, root, &tree, context, notices)?;
    }
    name::refuse_enclosed_wiki(root, &tree)?;
    Ok(tree)
}

/// Refuses FIFOs that would block `git status`.
///
/// The index also names tracked files in hidden and excluded folders. Read
/// their paths with `ls-files`, which needs no attributes, using the same
/// literal scope as `status`.
pub(crate) fn refuse_irregular_status_inputs(
    git: &Git,
    root: &Path,
    scope: &RelativePath,
    context: Context<'_>,
) -> Result<(), MergeDriverError> {
    if !git::in_repository(git, root) {
        return Ok(());
    }
    let pathspec = format!("./{scope}");
    let args = [
        "--no-optional-locks",
        "--literal-pathspecs",
        "ls-files",
        "-z",
        "--",
        &pathspec,
    ];
    let listed = git.stdout(root, &args, None, context)?.unwrap_or_default();
    let tracked = listed
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty())
        .map(walk::parent);
    let folders = git::enclosing_folders(iter::once(scope.as_str().as_bytes()).chain(tracked));
    let personal = true;
    let inputs = git.inputs(root, personal, context)?;
    inputs.refuse(Input::Attributes, &folders, personal)?;
    inputs.refuse(Input::Ignores, &[] as &[&[u8]], personal)?;
    Ok(())
}

fn restamp_edited(
    plan: &mut Plan,
    mut edited: Vec<(Position, RelativePath)>,
) -> Result<(), StampError> {
    // Stamping a malformed block can make it look repairable on the next
    // run. Filter those files before mutating the plan or its notices.
    let malformed: HashSet<&str> = plan
        .notices()
        .iter()
        .filter_map(|notice| match notice {
            Notice::FrontmatterMalformed { path, .. } => Some(path.as_str()),
            _ => None,
        })
        .collect();
    edited.retain(|(_, path)| !malformed.contains(path.as_str()));
    let now = plan.now().to_owned();
    for (position, path) in edited {
        let kept = plan
            .kept_mut(position)
            .expect("the plan should keep the text of a file it found edited");
        let text = kept.text();
        let block = wiki_format::parse_page(text)
            .0
            .expect("a file edited since its stamp should hold a stamped block");
        let restamped = block.restamp_updated(&now)?;
        let text = format!("{}{}", restamped.as_str(), &text[block.as_str().len()..]);
        kept.stage(text);
        plan.emit(Notice::Restamp {
            path: path.as_str().to_owned(),
        });
    }
    Ok(())
}
