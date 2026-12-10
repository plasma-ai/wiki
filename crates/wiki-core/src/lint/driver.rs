//! The `lint` operation, v1's `Wiki.lint`: the issues of a wiki, with every
//! note of the run, and nothing written.
//!
//! The run keeps v1's order. The settings are checked and their warnings
//! said, and a link folder an alias leads back into the wiki is refused; the
//! scope resolves; the run refuses a scope inside a wiki of its own, a wiki
//! of the legacy layout and a settings file git still holds; the merge
//! driver's wiring is noted where it is half done; inside a repository the
//! scope is walked and the untrackable check runs; each link folder that
//! names no folder on this machine is noted; the clock is read; then the
//! plan is made, as `update` would make it, and the checks run.
//!
//! The checks run inside the stages of the plan, each while the text it
//! reads is in hand: a page's in the stage that plans the page, and a
//! folder's with its index's in the stage that builds the index's rows. A
//! failure of the plan ends the run before any check's, as in v1, where the
//! plan comes first. One pass then takes the findings in v1's order, folder
//! by folder in the walk's order: the folder's own and its index's, then
//! each file's name and, for a page, its own. The plan's notices are no
//! notes of `lint`, which reads the plan only for what `update` would
//! write.

use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::path::PurePath;
use wiki_pytext::text;

use crate::child::RunChildError;
use crate::clock;
use crate::context::Context;
use crate::context::Interrupted;
use crate::git;
use crate::link;
use crate::link::FenceOwner;
use crate::link::LinkWikiError;
use crate::link::Links;
use crate::link::SharedFence;
use crate::lint::CheckFileError;
use crate::lint::Checks;
use crate::lint::Findings;
use crate::lint::FolderFindings;
use crate::lint::Issue;
use crate::lint::LinkCheck;
use crate::merge_driver;
use crate::merge_driver::MergeDriverError;
use crate::name;
use crate::name::RefuseNestedWikiError;
use crate::name::ResolveNameError;
use crate::notice::Notice;
use crate::plan;
use crate::plan::IndexDraft;
use crate::plan::IndexStage;
use crate::plan::Listed;
use crate::plan::PageStage;
use crate::plan::PlanError;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::root::Places;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::Settings;
use crate::settings::ValidateNameError;
use crate::sweep;
use crate::sweep::Asked;
use crate::sweep::SweepError;
use crate::timing::Stage;
use crate::walk::INDEX;
use crate::walk::Listing;
use crate::walk::PatternSource;
use crate::walk::Tree;
use crate::walk::WalkError;

/// The page the probe of the merge attributes asks about beside the root's
/// index, v1's `_PAGE_PROBE`: a name in the root that a pattern for the
/// wiki's pages maps.
const PAGE_PROBE: &str = "page.md";

/// The suffix of a page.
const PAGE_SUFFIX: &str = ".md";

/// The failure of [`lint`], where v1 raises.
#[derive(Debug, thiserror::Error)]
pub enum LintError {
    /// A block of the settings fails its check, or a link folder resolves
    /// inside the wiki through an alias.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The scope names no folder the run can check.
    #[error(transparent)]
    Scope(ResolveNameError),
    /// The scope lies inside a wiki of its own.
    #[error(transparent)]
    Nested(#[from] RefuseNestedWikiError),
    /// The wiki is of the legacy layout, or has lost a settings file git
    /// still holds, or git cannot be asked which; or the untrackable check
    /// fails.
    #[error(transparent)]
    Sweep(SweepError),
    /// git cannot be run, for a reason other than a missing file (see
    /// [`Git::run`](crate::git::Git::run)), to read the merge driver's wiring.
    #[error(transparent)]
    Git(RunChildError),
    /// An attributes file git reads for the root is not a regular file, or
    /// git cannot be run to find them.
    #[error(transparent)]
    Attributes(MergeDriverError),
    /// The walk of the scope fails, or the cause of a row's target cannot
    /// be asked.
    #[error(transparent)]
    Walk(WalkError),
    /// The plan fails.
    #[error(transparent)]
    Plan(PlanError),
    /// A reader of a block meets a field whose first line holds no colon.
    #[error(transparent)]
    File(#[from] CheckFileError),
    /// A question a link's verdict needs fails.
    #[error(transparent)]
    Links(LinkWikiError),
    /// The naming policy cannot judge a name.
    #[error(transparent)]
    Name(#[from] ValidateNameError),
    /// The page a row names cannot be read.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<ResolveNameError> for LintError {
    fn from(error: ResolveNameError) -> Self {
        match error {
            ResolveNameError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Scope(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<SweepError> for LintError {
    fn from(error: SweepError) -> Self {
        match error {
            SweepError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Sweep(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<RunChildError> for LintError {
    fn from(error: RunChildError) -> Self {
        match error {
            RunChildError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Git(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<MergeDriverError> for LintError {
    fn from(error: MergeDriverError) -> Self {
        match error {
            MergeDriverError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Attributes(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WalkError> for LintError {
    fn from(error: WalkError) -> Self {
        match error {
            WalkError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Walk(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<PlanError> for LintError {
    fn from(error: PlanError) -> Self {
        match error {
            PlanError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Plan(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<LinkWikiError> for LintError {
    fn from(error: LinkWikiError) -> Self {
        match error {
            LinkWikiError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Links(error),
        }
    }
}

/// Returns the issues of the scope `name` of the wiki `listing` lists, in
/// v1's order, as v1's `lint` does: nothing is written. An empty name is the
/// whole wiki. `places` are the homes the run reads and `tzpath` the search
/// path of a zone, which a guest wiki of `links.external` reads, and
/// `pinned` is the instant `WIKI_FREEZE_TIME` pins, in seconds since the
/// epoch, where it pins one.
///
/// The run keeps v1's order of steps: the settings, the refusals, the
/// notes of the merge driver's wiring, the untrackable check and the link
/// folders, then the plan, with each file's checks run in the stage that
/// reads it, and the pass that takes their findings in v1's order
/// ([`pass`]). A settings key no setting has is an issue, ahead of the
/// pages', where the run finishes, and a warning among the notices where it
/// fails.
///
/// # Errors
///
/// Returns the failure v1 raises first, each described at [`LintError`]:
/// a failure of the plan before a failure of any check, and a check's at
/// the first file in v1's order whose check fails. The notices emitted
/// before it stay in the [`Run`].
pub fn lint(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    places: Places<'_>,
    tzpath: &[PathBuf],
    pinned: Option<i64>,
    context: Context<'_>,
) -> Run<Vec<Issue>, LintError> {
    let mut notices = Vec::new();
    let result = linted(
        listing,
        settings,
        name,
        places,
        tzpath,
        pinned,
        context,
        &mut notices,
    )
    .and_then(|found| {
        // NOTE: A run that finishes reports each unknown key as an issue, in
        // place of the warning that opens its notices; one that fails keeps
        // the warning, so the key still prints ahead of the error.
        let (mut issues, warnings) = settings.lint_warnings().map_err(LintError::Settings)?;
        notices.splice(..issues.len() + warnings.len(), warnings);
        issues.extend(found);
        Ok(issues)
    });
    Run { result, notices }
}

/// Lints the scope as [`lint`] does, and pushes each notice onto `notices`
/// as it is emitted.
#[expect(
    clippy::too_many_arguments,
    reason = "the inputs of `lint` and the notices it pushes onto"
)]
fn linted(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    places: Places<'_>,
    tzpath: &[PathBuf],
    pinned: Option<i64>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<Issue>, LintError> {
    // Check every block, say what the file holds to no effect, then check
    // the one rule of links.external that follows a path on disk.
    settings.validate().map_err(LintError::Settings)?;
    notices.extend(settings.warnings().map_err(LintError::Settings)?);
    let root = listing.root().to_path_buf();
    let folders = settings.links().map_err(LintError::Settings)?;
    link::refuse_aliased_link_folders(&root, folders).map_err(LintError::Settings)?;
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
    let git = listing.git();
    name::refuse_enclosing_wiki(&root, &scope)?;
    sweep::refuse_legacy_layout(&root)?;
    sweep::refuse_lost_settings(git, &root, Asked::NotYet, context)?;
    warn_merge_wiring(listing, context, notices)?;
    // Inside a repository the untrackable check walks the scope, and the
    // plan reads that walk; outside one the walk comes with the plan.
    let mut walked = None;
    if git::in_repository(git, &root) {
        let tree = walk(listing, &scope, context, notices)?;
        sweep::untrackable_rows(git, &root, &tree, context, notices)?;
        walked = Some(tree);
    }
    notices.extend(link::missing_link_folders(folders));
    let policy = settings.timestamp().map_err(LintError::Settings)?;
    let titles_required = settings.titles_required().map_err(LintError::Settings)?;
    let strict = settings.lint_strict().map_err(LintError::Settings)?;
    let now = clock::utc_now(policy, pinned);
    let tree = match walked {
        Some(tree) => tree,
        None => walk(listing, &scope, context, notices)?,
    };
    // Plan the scope under one stamp, and check each file in the stage that
    // reads it.
    let tree = plan::judge(&root, tree);
    let links = Links::new(&root, folders, places, tzpath, git);
    let fence = SharedFence::of(listing);
    let link_check = LinkCheck::new(&links, PatternSource::Settings(settings), &fence, strict);
    let checks = Checks::new(
        &root,
        settings,
        titles_required,
        policy,
        &now,
        &link_check,
        context,
    );
    let Staged {
        pages,
        page_findings,
        indexes,
        folder_findings,
    } = context.time(
        || Stage::Read,
        || {
            staged(
                &root,
                &tree,
                &now,
                settings,
                titles_required,
                &checks,
                context,
            )
        },
    )?;
    let Run {
        result,
        notices: finished,
    } = plan::finish(listing, now, pages, indexes, context);
    // NOTE: A fence the plan noticed git cannot draw is noticed once a run,
    // there, though the checks shared it before the plan drew it.
    let mut placed = HashSet::new();
    if finished.contains(&Notice::GitFenceUnavailable) {
        placed.insert(FenceOwner::Host);
    }
    notices.extend(finished);
    result?;
    context.time(
        || Stage::Rules,
        || pass(&tree, page_findings, folder_findings, &mut placed, notices),
    )
}

/// What the stages of the plan hand on, with what the checks found.
struct Staged {
    /// Each page's record, in the order of the pages.
    pages: Vec<Option<PageStage>>,
    /// Each page's findings, in the same order.
    page_findings: Vec<Option<Findings>>,
    /// Each index's record, deepest folder first.
    indexes: Vec<IndexStage>,
    /// The findings of each index's folder, in the same order.
    folder_findings: Vec<Option<FolderFindings>>,
}

/// What stage A hands on, with what the checks found: each page's record
/// and findings, in the order of the pages, `None` for a page found gone.
type CheckedPages = (Vec<Option<PageStage>>, Vec<Option<Findings>>);

/// What stage B hands on for the indexes, with what the checks found: each
/// index's record and its folder's findings, deepest folder first.
type CheckedFolders = (Vec<IndexStage>, Vec<Option<FolderFindings>>);

/// Runs the stages of the plan of `tree`, the judged walk of the wiki at
/// `root`, under the stamp `now`, with `checks` run in each: the pages
/// ([`check_pages`]), the blocks of the indexes, and the rows of the
/// indexes ([`check_folders`]).
///
/// # Errors
///
/// Returns the failure of the first page in the walk's order whose plan
/// failed, and [`LintError::Interrupted`] where `context` asks the run to
/// stop. An index's failure is kept with its record, for the plan's pass.
fn staged(
    root: &Path,
    tree: &Tree,
    now: &str,
    settings: &Settings,
    titles_required: bool,
    checks: &Checks<'_>,
    context: Context<'_>,
) -> Result<Staged, LintError> {
    let (pages, page_findings) = check_pages(root, tree, now, titles_required, checks, context)?;
    let drafts = plan::stage_index_blocks(root, tree, now, titles_required, context)?;
    let (indexes, folder_findings) =
        check_folders(root, tree, &pages, drafts, now, settings, checks, context)?;
    Ok(Staged {
        pages,
        page_findings,
        indexes,
        folder_findings,
    })
}

/// Runs stage A of the plan of `tree`, the judged walk of the wiki at
/// `root`, under the stamp `now`, with `checks` run on each page: each
/// page's record and its findings, in the order of the pages, `None` for a
/// page found gone. The first step of [`lint`]'s stages, which a test runs
/// in turn with the others.
///
/// # Errors
///
/// Returns the failure of the first page in the walk's order whose plan
/// failed, and [`LintError::Interrupted`] where `context` asks the run to
/// stop.
pub fn check_pages(
    root: &Path,
    tree: &Tree,
    now: &str,
    titles_required: bool,
    checks: &Checks<'_>,
    context: Context<'_>,
) -> Result<CheckedPages, LintError> {
    // NOTE: `lint` reads no text git lists, so no text is kept for it.
    let staged = plan::stage_checked_pages(
        root,
        tree,
        now,
        titles_required,
        &Listed::default(),
        &|file| checks.page(file),
        context,
    )?;
    Ok(staged
        .into_iter()
        .map(|stage| match stage {
            Some((stage, found)) => (Some(stage), Some(found)),
            None => (None, None),
        })
        .unzip())
}

/// Runs stage B for the indexes of the plan of `tree`, the judged walk of
/// the wiki at `root`, from `pages`, stage A's records, and `drafts`, the
/// indexes' blocks, under the stamp `now`, with `checks` run on each
/// folder: each index's record and its folder's findings, deepest folder
/// first. The last step of [`lint`]'s stages, which a test runs in turn
/// with the others.
///
/// # Errors
///
/// Returns [`LintError::Interrupted`] where `context` asks the run to stop.
/// An index's failure is kept with its record, for the plan's pass.
#[expect(
    clippy::too_many_arguments,
    reason = "each is an input of the stage: the walk, stage A's records and the indexes' blocks, the stamp, the naming policy, the checks and the run"
)]
pub fn check_folders(
    root: &Path,
    tree: &Tree,
    pages: &[Option<PageStage>],
    drafts: Vec<Result<IndexDraft, PlanError>>,
    now: &str,
    settings: &Settings,
    checks: &Checks<'_>,
    context: Context<'_>,
) -> Result<CheckedFolders, LintError> {
    // NOTE: `lint` reads no text git lists, so no text is kept for it.
    let staged = plan::stage_checked_index_rows(
        root,
        tree,
        pages,
        drafts,
        now,
        settings,
        &Listed::default(),
        &|view| checks.folder(view),
        context,
    )?;
    Ok(staged.into_iter().unzip())
}

/// Takes the findings of the checks in v1's order, folder by folder in the
/// walk's order of `tree`, the judged walk the plan was made from: the
/// folder's own and its index's, then each file's name and, for a page, its
/// own. Each finding's notices are pushed onto `notices`, with a fence git
/// cannot draw noticed at the first file that asked it that `placed` does
/// not hold, which then holds it.
///
/// `page_findings` are stage A's, in the order of the tree's pages, `None`
/// for a page stage A found gone, which the pass passes by, and
/// `folder_findings` are stage B's, deepest folder first, one for every
/// folder of a plan that did not fail. The pass is the last step of
/// [`lint`], and a test runs the stages and the pass in turn.
///
/// # Errors
///
/// Returns the failure of the first finding in that order that holds one.
///
/// # Panics
///
/// Panics where a folder has no findings, or the findings do not answer
/// for each page of the tree and each file of a folder.
pub fn pass(
    tree: &Tree,
    page_findings: Vec<Option<Findings>>,
    mut folder_findings: Vec<Option<FolderFindings>>,
    placed: &mut HashSet<FenceOwner>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<Issue>, LintError> {
    let mut issues = Vec::new();
    let mut take = |found: Findings| {
        notices.extend(found.noticed.place(placed));
        issues.extend(found.issues);
        found.failure.map_or(Ok(()), Err)
    };
    let mut pages = page_findings.into_iter();
    for (number, folder) in tree.folders.iter().enumerate() {
        let found = folder_findings[tree.folders.len() - 1 - number]
            .take()
            .expect("a plan that did not fail should have checked every folder");
        take(found.folder)?;
        let mut names = found.files.into_iter();
        for file in &folder.files {
            let page = (PurePath::new(file.as_str()).suffix() == PAGE_SUFFIX).then(|| {
                pages
                    .next()
                    .expect("stage A should answer for every page of the walk")
            });
            // A page gone since the walk is no file of the folder's listing.
            if let Some(None) = page {
                continue;
            }
            take(
                names
                    .next()
                    .expect("the folder's check should judge the name of every file it lists"),
            )?;
            if let Some(Some(found)) = page {
                take(found)?;
            }
        }
    }
    Ok(issues)
}

/// Walks the scope `scope`, and pushes each notice onto `notices` as it is
/// emitted.
fn walk(
    listing: &mut Listing<'_>,
    scope: &RelativePath,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Tree, LintError> {
    let Run {
        result,
        notices: walked,
    } = context.time(|| Stage::Walk, || listing.walk(scope, context));
    notices.extend(walked);
    Ok(result?)
}

/// Notes a merge driver half wired for the wiki the listing is of, as v1's
/// `_warn_merge_wiring` does: `.gitattributes` maps the indexes to
/// `merge=wiki` and git holds no driver of that name, or it maps the
/// indexes and not the pages.
///
/// The attributes are read once for the root's index and a page in the
/// root. A wiki with no mapping at all is unwired by choice, and one its
/// repository ignores merges nothing, so neither draws a note: whether it
/// is ignored is the probe that draws the fence, so its notice, where git
/// cannot draw it, is pushed onto `notices` here. An attributes file git
/// would read for the root that is not a regular file is refused first
/// ([`merge_driver::refuse_irregular_attributes`]).
///
/// # Errors
///
/// Returns [`LintError::Attributes`] for that file, [`LintError::Git`]
/// where git cannot be run for a reason other than a missing file (see
/// [`Git::run`](crate::git::Git::run)), and the errors of the fence's
/// probe.
fn warn_merge_wiring(
    listing: &mut Listing<'_>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(), LintError> {
    let root = listing.root().to_path_buf();
    let git = listing.git();
    // An attributes file that is not regular, such as a FIFO, would hold
    // check-attr until a writer came.
    merge_driver::refuse_irregular_attributes(git, &root, &[], context)?;
    let args = [
        "--no-optional-locks",
        "check-attr",
        "merge",
        "--",
        INDEX,
        PAGE_PROBE,
    ];
    let Some(attributes) = git.read(&root, &args, context)? else {
        return Ok(());
    };
    // git answers one `<path>: merge: <value>` line for each path.
    let attributes = String::from_utf8_lossy(&attributes);
    let lines: Vec<&str> = text::splitlines(&attributes).collect();
    let mapped = |path: &str| lines.contains(&format!("{path}: merge: wiki").as_str());
    if !mapped(INDEX) {
        return Ok(());
    }
    let driver = git.read(&root, &["config", "--get", "merge.wiki.driver"], context)?;
    if driver.is_none_or(|driver| driver.is_empty()) {
        notices.push(Notice::MergeDriverUnconfigured);
    }
    if !mapped(PAGE_PROBE) && !listing.ignores_wiki(context, notices)? {
        notices.push(Notice::PageMergeUnmapped);
    }
    Ok(())
}
